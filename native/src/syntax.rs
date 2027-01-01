//! Bounded native syntax frontend. The adapter receives semantic node records,
//! not a second token stream to lex/parse in PHP.
use crate::tree::Value;
use mago_allocator::LocalArena;
use mago_database::file::FileId;
use mago_names::{ResolvedNames, resolver::NameResolver};
use mago_span::{HasSpan, Span};
use mago_syntax::{cst::*, parser::parse_file_content};
use std::borrow::Cow;

type Result<T> = std::result::Result<T, String>;
fn text(value: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(value)
}
struct Emitter<'a, 'b> {
    names: &'a ResolvedNames<'b>,
    source: &'a str,
    trivia: Vec<(u32, u32, Cow<'a, str>, bool)>,
    lines: Vec<usize>,
}
impl Emitter<'_, '_> {
    fn node(&self, kind: &'static str, span: Span, fields: Value) -> Value {
        let mut node = fields;
        node["nodeType"] = Value::Static(kind);
        let start = span.start.offset as usize;
        let end = span.end.offset as usize;
        node["attributes"] = Value::position(
            start,
            end.saturating_sub(1),
            self.lines.partition_point(|&offset| offset <= start),
            self.lines.partition_point(|&offset| offset < end),
        );
        if let Value::Object(fields) = &mut node {
            fields.shrink();
        }
        node
    }
    fn comments(&self, mut node: Value, start: u32) -> Value {
        let mut comments = Vec::new();
        let mut boundary = start;
        // Trivia is in source order; start at the last comment that ends before the declaration.
        let preceding = self.trivia.partition_point(|(_, end, _, _)| *end <= start);
        for (a, b, content, doc) in self.trivia[..preceding].iter().rev() {
            if !self.source.as_bytes()[*b as usize..boundary as usize]
                .iter()
                .all(u8::is_ascii_whitespace)
            {
                break;
            }
            comments.push(json_move!({"_comment":if *doc { "Doc" } else { "Comment" },"text":&**content,"startLine":self.lines.partition_point(|&offset| offset <= *a as usize),"startFilePos":*a,"endLine":self.lines.partition_point(|&offset| offset < *b as usize),"endFilePos":b.saturating_sub(1)}));
            boundary = *a;
        }
        comments.reverse();
        node["attributes"]["comments"] = json_move!(comments);
        node
    }
    fn identifier(&self, id: &LocalIdentifier<'_>) -> Value {
        self.node("Identifier", id.span, json_move!({"name":text(id.value)}))
    }
    fn name(&self, id: &Identifier<'_>, function: bool) -> Value {
        let raw = text(id.value());
        let resolved = text(self.names.resolve(&id.span().start).unwrap_or(id.value()));
        let resolved = resolved.trim_start_matches('\\');
        if function && id.is_local() && !self.names.is_imported(&id.span().start) {
            let mut node = self.node("Name", id.span(), json_move!({"name":raw}));
            node["attributes"]["namespacedName"] = self.node(
                "Name_FullyQualified",
                id.span(),
                json_move!({"name":resolved}),
            );
            node
        } else {
            self.node(
                "Name_FullyQualified",
                id.span(),
                json_move!({"name":resolved}),
            )
        }
    }
    fn class_expr(&self, expr: &Expression<'_>) -> Result<Value> {
        match expr {
            Expression::Identifier(id) => Ok(self.name(id,false)),
            Expression::Self_(keyword) | Expression::Parent(keyword) | Expression::Static(keyword) => Ok(self.node("Name",keyword.span(),json_move!({"name":text(&self.source.as_bytes()[keyword.span().start.offset as usize..keyword.span().end.offset as usize])}))),
            _ => self.expr(expr),
        }
    }
    fn hint(&self, hint: &Hint<'_>) -> Result<Value> {
        let value = match hint {
            Hint::Identifier(id) => self.name(id,false),
            Hint::Nullable(n) => self.node("NullableType",n.span(),json_move!({"type":self.hint(n.hint)?})),
            Hint::Parenthesized(n) => self.hint(n.hint)?,
            Hint::Union(n) => self.node("UnionType",n.span(),json_move!({"types":self.hint_members(hint,true)?})),
            Hint::Intersection(n) => self.node("IntersectionType",n.span(),json_move!({"types":self.hint_members(hint,false)?})),
            Hint::Self_(k) | Hint::Static(k) | Hint::Parent(k) => self.node("Name",k.span(),json_move!({"name":self.slice(k.span())})),
            _ => self.node("Identifier",hint.span(),json_move!({"name":&self.source[hint.span().start.offset as usize..hint.span().end.offset as usize]})),
        };
        Ok(value)
    }
    fn slice(&self, span: Span) -> &str {
        &self.source[span.start.offset as usize..span.end.offset as usize]
    }
    /// Flattens nested binary union (or intersection) hints into php-parser's flat type list.
    fn hint_members(&self, hint: &Hint<'_>, union: bool) -> Result<Vec<Value>> {
        match hint {
            Hint::Union(n) if union => Ok([
                self.hint_members(n.left, true)?,
                self.hint_members(n.right, true)?,
            ]
            .concat()),
            Hint::Intersection(n) if !union => Ok([
                self.hint_members(n.left, false)?,
                self.hint_members(n.right, false)?,
            ]
            .concat()),
            Hint::Parenthesized(n) if !union => self.hint_members(n.hint, false),
            _ => Ok(vec![self.hint(hint)?]),
        }
    }
    fn direct(&self, v: &DirectVariable<'_>) -> Value {
        self.node(
            "Expr_Variable",
            v.span(),
            json_move!({"name":text(v.name).trim_start_matches('$')}),
        )
    }
    fn exprs<'x>(
        &self,
        values: impl IntoIterator<Item = &'x &'x Expression<'x>>,
    ) -> Result<Vec<Value>> {
        values.into_iter().map(|e| self.expr(e)).collect()
    }
    /// Destructuring targets are `Expr_List` in php-parser, also for the short `[...]` form.
    fn target(&self, expr: &Expression<'_>) -> Result<Value> {
        match expr {
            Expression::Array(a) => self.list(expr.span(), &a.elements, 2),
            Expression::List(a) => self.list(expr.span(), &a.elements, 1),
            _ => self.expr(expr),
        }
    }
    fn list(
        &self,
        span: Span,
        items: &TokenSeparatedSequence<'_, ArrayElement<'_>>,
        list_kind: u8,
    ) -> Result<Value> {
        let mut node = self.array(span, items, true)?;
        node["nodeType"] = json_move!("Expr_List");
        node["attributes"]["kind"] = json_move!(list_kind);
        Ok(node)
    }
    fn selector(&self, selector: &ClassLikeMemberSelector<'_>) -> Result<Value> {
        match selector {
            ClassLikeMemberSelector::Identifier(id) => Ok(self.identifier(id)),
            ClassLikeMemberSelector::Variable(v) => self.variable(v),
            ClassLikeMemberSelector::Expression(e) => self.expr(e.expression),
            _ => Err("Unsupported native syntax: missing member selector".into()),
        }
    }
    fn variable(&self, v: &Variable<'_>) -> Result<Value> {
        match v {
            Variable::Direct(v) => Ok(self.node(
                "Expr_Variable",
                v.span(),
                json_move!({"name":text(v.name).trim_start_matches('$')}),
            )),
            Variable::Indirect(v) => Ok(self.node(
                "Expr_Variable",
                v.span(),
                json_move!({"name":self.expr(v.expression)?}),
            )),
            Variable::Nested(v) => Ok(self.node(
                "Expr_Variable",
                v.span(),
                json_move!({"name":self.variable(v.variable)?}),
            )),
        }
    }
    fn args(&self, list: &ArgumentList<'_>) -> Result<Vec<Value>> {
        list.arguments
            .iter()
            .map(|arg| {
                let (value, name, unpack) = match arg {
                    Argument::Positional(arg) => (arg.value, Value::Null, arg.ellipsis.is_some()),
                    Argument::Named(arg) => (arg.value, self.identifier(&arg.name), false),
                };
                Ok(self.node(
                    "Arg",
                    arg.span(),
                    json_move!({"value":self.expr(value)?,"name":name,"unpack":unpack,"byRef":false}),
                ))
            })
            .collect()
    }
    fn partial_args(&self, list: &PartialArgumentList<'_>) -> Result<Vec<Value>> {
        list.arguments
            .iter()
            .map(|arg| {
                let (value, name, unpack) = match arg {
                    PartialArgument::Positional(a) => (a.value, Value::Null, a.ellipsis.is_some()),
                    PartialArgument::Named(a) => (a.value, self.identifier(&a.name), false),
                    PartialArgument::VariadicPlaceholder(_) => {
                        return Ok(self.node("VariadicPlaceholder", arg.span(), json_move!({})));
                    }
                    PartialArgument::Placeholder(_) => {
                        return Ok(self.node("ArgPlaceholder", arg.span(), json_move!({"name":Value::Null})));
                    }
                    PartialArgument::NamedPlaceholder(a) => {
                        return Ok(self.node(
                            "ArgPlaceholder",
                            arg.span(),
                            json_move!({"name":self.identifier(&a.name)}),
                        ));
                    }
                };
                Ok(self.node(
                    "Arg",
                    arg.span(),
                    json_move!({"value":self.expr(value)?,"name":name,"unpack":unpack,"byRef":false}),
                ))
            })
            .collect()
    }
    fn attrs(&self, lists: &Sequence<'_, AttributeList<'_>>) -> Result<Vec<Value>> {
        lists.iter().map(|group| {
            let attrs: Result<Vec<_>> = group.attributes.iter().map(|a| Ok(self.node("Attribute",a.span(),json_move!({"name":self.name(&a.name,false),"args":a.argument_list.as_ref().map(|args| self.partial_args(args)).transpose()?.unwrap_or_default()})))).collect();
            Ok(self.node("AttributeGroup",group.span(),json_move!({"attrs":attrs?})))
        }).collect()
    }
    fn flags(&self, modifiers: &Sequence<'_, Modifier<'_>>) -> u32 {
        modifiers
            .iter()
            .map(|m| match m {
                Modifier::Public(_) => 1,
                Modifier::Protected(_) => 2,
                Modifier::Private(_) => 4,
                Modifier::Static(_) => 8,
                Modifier::Abstract(_) => 16,
                Modifier::Final(_) => 32,
                Modifier::Readonly(_) => 64,
                Modifier::PublicSet(_) => 128,
                Modifier::ProtectedSet(_) => 256,
                Modifier::PrivateSet(_) => 512,
            })
            .fold(0, |a, b| a | b)
    }
    fn params(&self, list: &FunctionLikeParameterList<'_>) -> Result<Vec<Value>> {
        list.parameters.iter().map(|p| { if p.hooks.is_some() { return Err("Unsupported native syntax: promoted property hooks".into()); } Ok(self.node("Param",p.span(),json_move!({"var":self.node("Expr_Variable",p.variable.span(),json_move!({"name":text(p.variable.name).trim_start_matches('$')})),"type":p.hint.as_ref().map(|h|self.hint(h)).transpose()?,"default":p.default_value.as_ref().map(|v|self.expr(v.value)).transpose()?,"byRef":p.ampersand.is_some(),"variadic":p.ellipsis.is_some(),"flags":self.flags(&p.modifiers),"attrGroups":self.attrs(&p.attribute_lists)?,"hooks":[]}))) }).collect()
    }
    fn array(
        &self,
        span: Span,
        items: &TokenSeparatedSequence<'_, ArrayElement<'_>>,
        destructuring: bool,
    ) -> Result<Value> {
        let items: Result<Vec<_>> = items
            .iter()
            .map(|item| {
                let (key, value, unpack) = match item {
                    ArrayElement::Value(a) => (Value::Null, a.value, false),
                    ArrayElement::KeyValue(a) => (self.expr(a.key)?, a.value, false),
                    ArrayElement::Variadic(a) => (Value::Null, a.value, true),
                    ArrayElement::Missing(_) => return Ok(Value::Null),
                };
                let (value, by_ref) = match value {
                    Expression::UnaryPrefix(reference) if reference.operator.is_reference() => {
                        (reference.operand, true)
                    }
                    value => (value, false),
                };
                let value = if destructuring {
                    self.target(value)?
                } else {
                    self.expr(value)?
                };
                Ok(self.node(
                    "ArrayItem",
                    item.span(),
                    json_move!({"key":key,"value":value,"unpack":unpack,"byRef":by_ref}),
                ))
            })
            .collect();
        Ok(self.node("Expr_Array", span, json_move!({"items":items?})))
    }
    fn expr(&self, expr: &Expression<'_>) -> Result<Value> {
        let span = expr.span();
        Ok(match expr {
            Expression::Parenthesized(p) => self.expr(p.expression)?,
            Expression::Variable(v) => self.variable(v)?,
            Expression::Identifier(id) => self.node("Expr_ConstFetch",span,json_move!({"name":self.name(id,true)})),
            Expression::ConstantAccess(c) => self.node("Expr_ConstFetch",span,json_move!({"name":self.name(&c.name,true)})),
            Expression::Literal(value) => match value {
                Literal::String(v) => self.node("Scalar_String",span,json_move!({"value":std::str::from_utf8(v.value.ok_or("Unsupported native syntax: undecoded string")?).map_err(|_|"Unsupported native syntax: binary string")?})),
                Literal::Integer(v) => self.node("Scalar_Int",span,json_move!({"value":i64::try_from(v.value.ok_or("Unsupported native syntax: integer literal")?).map_err(|_|"Unsupported native syntax: large integer")?})),
                Literal::Float(v) if v.value.0.is_finite() => self.node("Scalar_Float",span,json_move!({"value":v.value.0})),
                Literal::Float(_) => return Err("Unsupported native syntax: non-finite float literal".into()),
                Literal::True(_) | Literal::False(_) | Literal::Null(_) => self.node("Expr_ConstFetch",span,json_move!({"name":self.node("Name",span,json_move!({"name":&self.source[span.start.offset as usize..span.end.offset as usize]}))})),
            },
            Expression::Instantiation(n) => self.node("Expr_New",span,json_move!({"class":self.class_expr(n.class)?,"args":n.argument_list.as_ref().map(|a|self.args(a)).transpose()?.unwrap_or_default()})),
            Expression::Call(c) => match c {
                Call::Function(c) => self.node("Expr_FuncCall",span,json_move!({"name":match c.function { Expression::Identifier(id) => self.name(id,true), _ => self.expr(c.function)? },"args":self.args(&c.argument_list)?})),
                Call::Method(c) => self.node("Expr_MethodCall",span,json_move!({"var":self.expr(c.object)?,"name":self.selector(&c.method)?,"args":self.args(&c.argument_list)?})),
                Call::NullSafeMethod(c) => self.node("Expr_NullsafeMethodCall",span,json_move!({"var":self.expr(c.object)?,"name":self.selector(&c.method)?,"args":self.args(&c.argument_list)?})),
                Call::StaticMethod(c) => self.node("Expr_StaticCall",span,json_move!({"class":self.class_expr(c.class)?,"name":self.selector(&c.method)?,"args":self.args(&c.argument_list)?})),
            },
            Expression::PartialApplication(c) => match c {
                PartialApplication::Function(c) => self.node("Expr_FuncCall",span,json_move!({"name":match c.function { Expression::Identifier(id) => self.name(id,true), _ => self.expr(c.function)? },"args":self.partial_args(&c.argument_list)?})),
                PartialApplication::Method(c) => self.node("Expr_MethodCall",span,json_move!({"var":self.expr(c.object)?,"name":self.selector(&c.method)?,"args":self.partial_args(&c.argument_list)?})),
                PartialApplication::StaticMethod(c) => self.node("Expr_StaticCall",span,json_move!({"class":self.class_expr(c.class)?,"name":self.selector(&c.method)?,"args":self.partial_args(&c.argument_list)?})),
            },
            Expression::Access(a) => match a {
                Access::Property(a) => self.node("Expr_PropertyFetch",span,json_move!({"var":self.expr(a.object)?,"name":self.selector(&a.property)?})),
                Access::NullSafeProperty(a) => self.node("Expr_NullsafePropertyFetch",span,json_move!({"var":self.expr(a.object)?,"name":self.selector(&a.property)?})),
                Access::StaticProperty(a) => self.node("Expr_StaticPropertyFetch",span,json_move!({"class":self.class_expr(a.class)?,"name":match &a.property { Variable::Direct(v) => self.node("VarLikeIdentifier",v.span(),json_move!({"name":text(v.name).trim_start_matches('$')})), v => self.variable(v)? }})),
                Access::ClassConstant(a) => self.node("Expr_ClassConstFetch",span,json_move!({"class":self.class_expr(a.class)?,"name":match &a.constant { ClassLikeConstantSelector::Identifier(id) => self.identifier(id), ClassLikeConstantSelector::Expression(e) => self.expr(e.expression)?, _ => return Err("Unsupported native syntax: missing constant selector".into()) }})),
            },
            Expression::Assignment(a) => {
                if let Expression::UnaryPrefix(reference) = a.rhs && reference.operator.is_reference() {
                    self.node("Expr_AssignRef",span,json_move!({"var":self.target(a.lhs)?,"expr":self.expr(reference.operand)?}))
                } else {
                    let kind = match &a.operator {
                        AssignmentOperator::Assign(_) => "Expr_Assign",
                        AssignmentOperator::Addition(_) => "Expr_AssignOp_Plus",
                        AssignmentOperator::Subtraction(_) => "Expr_AssignOp_Minus",
                        AssignmentOperator::Multiplication(_) => "Expr_AssignOp_Mul",
                        AssignmentOperator::Division(_) => "Expr_AssignOp_Div",
                        AssignmentOperator::Modulo(_) => "Expr_AssignOp_Mod",
                        AssignmentOperator::Exponentiation(_) => "Expr_AssignOp_Pow",
                        AssignmentOperator::Concat(_) => "Expr_AssignOp_Concat",
                        AssignmentOperator::BitwiseAnd(_) => "Expr_AssignOp_BitwiseAnd",
                        AssignmentOperator::BitwiseOr(_) => "Expr_AssignOp_BitwiseOr",
                        AssignmentOperator::BitwiseXor(_) => "Expr_AssignOp_BitwiseXor",
                        AssignmentOperator::LeftShift(_) => "Expr_AssignOp_ShiftLeft",
                        AssignmentOperator::RightShift(_) => "Expr_AssignOp_ShiftRight",
                        AssignmentOperator::Coalesce(_) => "Expr_AssignOp_Coalesce",
                    };
                    let var = if kind == "Expr_Assign" { self.target(a.lhs)? } else { self.expr(a.lhs)? };
                    self.node(kind,span,json_move!({"var":var,"expr":self.expr(a.rhs)?}))
                }
            },
            Expression::Binary(b) => {
                if matches!(b.operator,BinaryOperator::Instanceof(_)) { self.node("Expr_Instanceof",span,json_move!({"expr":self.expr(b.lhs)?,"class":self.class_expr(b.rhs)?})) }
                else { let operator = match b.operator { BinaryOperator::Addition(_) => "Expr_BinaryOp_Plus", BinaryOperator::Subtraction(_) => "Expr_BinaryOp_Minus", BinaryOperator::Multiplication(_) => "Expr_BinaryOp_Mul", BinaryOperator::Division(_) => "Expr_BinaryOp_Div", BinaryOperator::Modulo(_) => "Expr_BinaryOp_Mod", BinaryOperator::Equal(_) => "Expr_BinaryOp_Equal", BinaryOperator::NotEqual(_) | BinaryOperator::AngledNotEqual(_) => "Expr_BinaryOp_NotEqual", BinaryOperator::Identical(_) => "Expr_BinaryOp_Identical", BinaryOperator::NotIdentical(_) => "Expr_BinaryOp_NotIdentical", BinaryOperator::LessThan(_) => "Expr_BinaryOp_Smaller", BinaryOperator::LessThanOrEqual(_) => "Expr_BinaryOp_SmallerOrEqual", BinaryOperator::GreaterThan(_) => "Expr_BinaryOp_Greater", BinaryOperator::GreaterThanOrEqual(_) => "Expr_BinaryOp_GreaterOrEqual", BinaryOperator::And(_) => "Expr_BinaryOp_BooleanAnd", BinaryOperator::Or(_) => "Expr_BinaryOp_BooleanOr", BinaryOperator::NullCoalesce(_) => "Expr_BinaryOp_Coalesce", BinaryOperator::StringConcat(_) => "Expr_BinaryOp_Concat", BinaryOperator::Exponentiation(_) => "Expr_BinaryOp_Pow", BinaryOperator::BitwiseAnd(_) => "Expr_BinaryOp_BitwiseAnd", BinaryOperator::BitwiseOr(_) => "Expr_BinaryOp_BitwiseOr", BinaryOperator::BitwiseXor(_) => "Expr_BinaryOp_BitwiseXor", BinaryOperator::LeftShift(_) => "Expr_BinaryOp_ShiftLeft", BinaryOperator::RightShift(_) => "Expr_BinaryOp_ShiftRight", BinaryOperator::Spaceship(_) => "Expr_BinaryOp_Spaceship", BinaryOperator::LowAnd(_) => "Expr_BinaryOp_LogicalAnd", BinaryOperator::LowOr(_) => "Expr_BinaryOp_LogicalOr", BinaryOperator::LowXor(_) => "Expr_BinaryOp_LogicalXor", BinaryOperator::Instanceof(_) => unreachable!() }; self.node(operator,span,json_move!({"left":self.expr(b.lhs)?,"right":self.expr(b.rhs)?})) }
            },
            Expression::Yield(y) => match y {
                Yield::Value(y) => self.node("Expr_Yield",span,json_move!({"key":null,"value":y.value.map(|v|self.expr(v)).transpose()?})),
                Yield::Pair(y) => self.node("Expr_Yield",span,json_move!({"key":self.expr(y.key)?,"value":self.expr(y.value)?})),
                Yield::From(y) => self.node("Expr_YieldFrom",span,json_move!({"expr":self.expr(y.iterator)?})),
            },
            Expression::Pipe(p) => self.node("Expr_BinaryOp_Pipe",span,json_move!({"left":self.expr(p.input)?,"right":self.expr(p.callable)?})),
            Expression::Conditional(c) => self.node("Expr_Ternary",span,json_move!({"cond":self.expr(c.condition)?,"if":c.then.map(|e|self.expr(e)).transpose()?,"else":self.expr(c.r#else)?})),
            Expression::Array(a) => self.array(span,&a.elements,false)?,
            Expression::LegacyArray(a) => self.array(span,&a.elements,false)?,
            Expression::List(a) => self.list(span,&a.elements,1)?,
            Expression::ArrayAccess(a) => self.node("Expr_ArrayDimFetch",span,json_move!({"var":self.expr(a.array)?,"dim":self.expr(a.index)?})),
            Expression::ArrayAppend(a) => self.node("Expr_ArrayDimFetch",span,json_move!({"var":self.expr(a.array)?,"dim":null})),
            Expression::Throw(t) => self.node("Expr_Throw",span,json_move!({"expr":self.expr(t.exception)?})),
            Expression::UnaryPrefix(u) => { let kind = match u.operator { UnaryPrefixOperator::Not(_) => "Expr_BooleanNot", UnaryPrefixOperator::Negation(_) => "Expr_UnaryMinus", UnaryPrefixOperator::Plus(_) => "Expr_UnaryPlus", UnaryPrefixOperator::PreIncrement(_) => "Expr_PreInc", UnaryPrefixOperator::PreDecrement(_) => "Expr_PreDec", UnaryPrefixOperator::BitwiseNot(_) => "Expr_BitwiseNot", UnaryPrefixOperator::ErrorControl(_) => "Expr_ErrorSuppress",
                UnaryPrefixOperator::ArrayCast(..) => "Expr_Cast_Array", UnaryPrefixOperator::BoolCast(..) | UnaryPrefixOperator::BooleanCast(..) => "Expr_Cast_Bool", UnaryPrefixOperator::DoubleCast(..) | UnaryPrefixOperator::RealCast(..) | UnaryPrefixOperator::FloatCast(..) => "Expr_Cast_Double",
                UnaryPrefixOperator::IntCast(..) | UnaryPrefixOperator::IntegerCast(..) => "Expr_Cast_Int", UnaryPrefixOperator::ObjectCast(..) => "Expr_Cast_Object", UnaryPrefixOperator::UnsetCast(..) => "Expr_Cast_Unset", UnaryPrefixOperator::StringCast(..) | UnaryPrefixOperator::BinaryCast(..) => "Expr_Cast_String", UnaryPrefixOperator::VoidCast(..) => "Expr_Cast_Void",
                UnaryPrefixOperator::Reference(_) => return Err("Unsupported native syntax: reference outside assignment, array or foreach".into()) };
                // php-parser names the operand of ++/-- `var`, of every other prefix operator `expr`.
                let field = if matches!(u.operator, UnaryPrefixOperator::PreIncrement(_) | UnaryPrefixOperator::PreDecrement(_)) { "var" } else { "expr" };
                self.node(kind,span,json_move!({field:self.expr(u.operand)?})) },
            Expression::UnaryPostfix(u) => self.node(match u.operator { UnaryPostfixOperator::PostIncrement(_) => "Expr_PostInc", UnaryPostfixOperator::PostDecrement(_) => "Expr_PostDec" },span,json_move!({"var":self.expr(u.operand)?})),
            Expression::Closure(c) => self.node("Expr_Closure",span,json_move!({"params":self.params(&c.parameter_list)?,"uses":c.use_clause.as_ref().map(|u| u.variables.iter().map(|v|self.node("ClosureUse",v.span(),json_move!({"var":self.node("Expr_Variable",v.variable.span(),json_move!({"name":text(v.variable.name).trim_start_matches('$')})),"byRef":v.ampersand.is_some()}))).collect::<Vec<_>>()).unwrap_or_default(),"stmts":self.statements(c.body.statements.as_slice())?,"attrGroups":self.attrs(&c.attribute_lists)?,"returnType":c.return_type_hint.as_ref().map(|h|self.hint(&h.hint)).transpose()?,"static":c.r#static.is_some(),"byRef":c.ampersand.is_some()})),
            Expression::ArrowFunction(c) => self.node("Expr_ArrowFunction",span,json_move!({"params":self.params(&c.parameter_list)?,"expr":self.expr(c.expression)?,"attrGroups":self.attrs(&c.attribute_lists)?,"returnType":c.return_type_hint.as_ref().map(|h|self.hint(&h.hint)).transpose()?,"static":c.r#static.is_some(),"byRef":c.ampersand.is_some()})),
            Expression::Clone(c) => self.node("Expr_Clone",span,json_move!({"expr":self.expr(c.object)?})),
            Expression::Match(m) => self.node("Expr_Match",span,json_move!({"cond":self.expr(m.expression)?,"arms":m.arms.iter().map(|arm| Ok(match arm {
                MatchArm::Expression(a) => self.node("MatchArm",arm.span(),json_move!({"conds":self.exprs(a.conditions.iter())?,"body":self.expr(a.expression)?})),
                MatchArm::Default(a) => self.node("MatchArm",arm.span(),json_move!({"conds":null,"body":self.expr(a.expression)?})),
            })).collect::<Result<Vec<_>>>()?})),
            Expression::Construct(c) => match c {
                Construct::Isset(c) => self.node("Expr_Isset",span,json_move!({"vars":self.exprs(c.values.iter())?})),
                Construct::Empty(c) => self.node("Expr_Empty",span,json_move!({"expr":self.expr(c.value)?})),
                Construct::Eval(c) => self.node("Expr_Eval",span,json_move!({"expr":self.expr(c.value)?})),
                Construct::Include(c) => self.node("Expr_Include",span,json_move!({"expr":self.expr(c.value)?,"type":1})),
                Construct::IncludeOnce(c) => self.node("Expr_Include",span,json_move!({"expr":self.expr(c.value)?,"type":2})),
                Construct::Require(c) => self.node("Expr_Include",span,json_move!({"expr":self.expr(c.value)?,"type":3})),
                Construct::RequireOnce(c) => self.node("Expr_Include",span,json_move!({"expr":self.expr(c.value)?,"type":4})),
                Construct::Print(c) => self.node("Expr_Print",span,json_move!({"expr":self.expr(c.value)?})),
                Construct::Exit(ExitConstruct { arguments, .. }) | Construct::Die(DieConstruct { arguments, .. }) => {
                    let mut args = arguments.as_ref().map(|a| self.args(a)).transpose()?.unwrap_or_default();
                    if args.len() > 1 || args.first().is_some_and(|a| a["name"] != Value::Null || a["unpack"] == true) {
                        return Err("Unsupported native syntax: exit with multiple or named arguments".into());
                    }
                    let mut node = self.node("Expr_Exit",span,json_move!({"expr":args.pop().map(|mut a| a["value"].take())}));
                    node["attributes"]["kind"] = json_move!(if matches!(c, Construct::Die(_)) { 2 } else { 1 });
                    node
                }
            },
            Expression::MagicConstant(m) => self.node(match m {
                MagicConstant::Line(_) => "Scalar_MagicConst_Line", MagicConstant::File(_) => "Scalar_MagicConst_File", MagicConstant::Directory(_) => "Scalar_MagicConst_Dir",
                MagicConstant::Trait(_) => "Scalar_MagicConst_Trait", MagicConstant::Method(_) => "Scalar_MagicConst_Method", MagicConstant::Function(_) => "Scalar_MagicConst_Function",
                MagicConstant::Property(_) => "Scalar_MagicConst_Property", MagicConstant::Namespace(_) => "Scalar_MagicConst_Namespace", MagicConstant::Class(_) => "Scalar_MagicConst_Class",
            },span,json_move!({})),
            Expression::CompositeString(s) => {
                let parts = s.parts();
                let shell = matches!(s, CompositeString::ShellExecute(_));
                if !shell && parts.iter().all(|p| matches!(p, StringPart::Literal(_))) {
                    let mut value = Vec::new();
                    for part in parts.iter() { if let StringPart::Literal(l) = part { value.extend_from_slice(l.value.ok_or("Unsupported native syntax: undecoded string")?); } }
                    self.node("Scalar_String",span,json_move!({"value":String::from_utf8(value).map_err(|_|"Unsupported native syntax: binary string")?}))
                } else {
                    // Mago splits heredoc literals at line/indentation boundaries; php-parser keeps
                    // one part per literal run and drops empty runs.
                    let mut out: Vec<Value> = Vec::new();
                    let mut run: Option<(Span, Vec<u8>)> = None;
                    let flush = |run: &mut Option<(Span, Vec<u8>)>, out: &mut Vec<Value>| -> Result<()> {
                        if let Some((span, bytes)) = run.take() && !bytes.is_empty() {
                            out.push(self.node("InterpolatedStringPart",span,json_move!({"value":String::from_utf8(bytes).map_err(|_|"Unsupported native syntax: binary string")?})));
                        }
                        Ok(())
                    };
                    for part in parts.iter() {
                        match part {
                            StringPart::Literal(l) => {
                                let bytes = l.value.ok_or("Unsupported native syntax: undecoded string")?;
                                match &mut run { Some((span, value)) => { *span = span.join(l.span); value.extend_from_slice(bytes); }, None => run = Some((l.span, bytes.to_vec())) }
                            }
                            StringPart::Expression(e) => { flush(&mut run,&mut out)?; out.push(self.expr(e)?); }
                            StringPart::BracedExpression(e) => { flush(&mut run,&mut out)?; out.push(self.expr(e.expression)?); }
                        }
                    }
                    flush(&mut run,&mut out)?;
                    let parts = out;
                    self.node(if shell { "Expr_ShellExec" } else { "Scalar_InterpolatedString" },span,json_move!({"parts":parts}))
                }
            },
            Expression::AnonymousClass(c) => {
                let class = self.node("Stmt_Class",span,json_move!({"name":null,"namespacedName":null,"flags":self.flags(&c.modifiers),"extends":c.extends.as_ref().and_then(|e|e.types.first()).map(|id|self.name(id,false)),"implements":c.implements.as_ref().map(|i|i.types.iter().map(|id|self.name(id,false)).collect::<Vec<_>>()).unwrap_or_default(),"stmts":self.members(&c.members)?,"attrGroups":self.attrs(&c.attribute_lists)?}));
                self.node("Expr_New",span,json_move!({"class":class,"args":c.argument_list.as_ref().map(|a|self.partial_args(a)).transpose()?.unwrap_or_default()}))
            },
            _ => return Err(format!("Unsupported native syntax: expression {expr}")),
        })
    }
    fn statements(&self, statements: &[Statement<'_>]) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        for stmt in statements {
            if let Statement::Block(block) = stmt {
                result.extend(self.statements(block.statements.as_slice())?);
                continue;
            }
            if let Some(value) = self.statement(stmt)? {
                result.push(value);
            }
        }
        Ok(result)
    }
    fn statement(&self, stmt: &Statement<'_>) -> Result<Option<Value>> {
        let span = stmt.span();
        let value = match stmt {
            Statement::OpeningTag(_) | Statement::ClosingTag(_) | Statement::Inline(_) | Statement::Use(_) => return Ok(None),
            Statement::Declare(d) => self.node("Stmt_Declare",span,json_move!({"declares":d.items.iter().map(|item|Ok(self.node("DeclareItem",item.span(),json_move!({"key":self.identifier(&item.name),"value":self.expr(item.value)?})))).collect::<Result<Vec<_>>>()?,"stmts":match &d.body { DeclareBody::Statement(Statement::Noop(_)) => None, DeclareBody::Statement(stmt) => Some(self.statements(std::slice::from_ref(*stmt))?), DeclareBody::ColonDelimited(body) => Some(self.statements(body.statements.as_slice())?) }})),
            Statement::Noop(_) => self.node("Stmt_Nop",span,json_move!({})),
            Statement::Namespace(n) => self.node("Stmt_Namespace",span,json_move!({"name":n.name.as_ref().map(|id| self.node("Name",id.span(),json_move!({"name":text(id.value())}))),"stmts":self.statements(n.statements().as_slice())?})),
            Statement::Class(c) => self.comments(self.node("Stmt_Class",span,json_move!({"name":self.identifier(&c.name),"namespacedName":self.node("Name_FullyQualified",c.name.span,json_move!({"name":text(self.names.resolve(&c.name.span.start).unwrap_or(c.name.value))})),"flags":self.flags(&c.modifiers),"extends":c.extends.as_ref().and_then(|e|e.types.first()).map(|id|self.name(id,false)),"implements":c.implements.as_ref().map(|i|i.types.iter().map(|id|self.name(id,false)).collect::<Vec<_>>()).unwrap_or_default(),"stmts":self.members(&c.members)?,"attrGroups":self.attrs(&c.attribute_lists)?})),span.start.offset),
            Statement::Trait(t) => self.comments(self.node("Stmt_Trait",span,json_move!({"name":self.identifier(&t.name),"namespacedName":self.node("Name_FullyQualified",t.name.span,json_move!({"name":text(self.names.resolve(&t.name.span.start).unwrap_or(t.name.value))})),"stmts":self.members(&t.members)?,"attrGroups":self.attrs(&t.attribute_lists)?})),span.start.offset),
            Statement::Interface(i) => self.comments(self.node("Stmt_Interface",span,json_move!({"name":self.identifier(&i.name),"namespacedName":self.node("Name_FullyQualified",i.name.span,json_move!({"name":text(self.names.resolve(&i.name.span.start).unwrap_or(i.name.value))})),"extends":i.extends.as_ref().map(|e|e.types.iter().map(|id|self.name(id,false)).collect::<Vec<_>>()).unwrap_or_default(),"stmts":self.members(&i.members)?,"attrGroups":self.attrs(&i.attribute_lists)?})),span.start.offset),
            Statement::Constant(c) => self.node("Stmt_Const",span,json_move!({"attrGroups":self.attrs(&c.attribute_lists)?,"consts":c.items.iter().map(|item| Ok(self.node("Const",item.span(),json_move!({"name":self.identifier(&item.name),"namespacedName":self.node("Name_FullyQualified",item.name.span,json_move!({"name":text(self.names.resolve(&item.name.span.start).unwrap_or(item.name.value))})),"value":self.expr(item.value)?})))).collect::<Result<Vec<_>>>()?})),
            Statement::Function(f) => self.comments(self.node("Stmt_Function",span,json_move!({"name":self.identifier(&f.name),"namespacedName":self.node("Name_FullyQualified",f.name.span,json_move!({"name":text(self.names.resolve(&f.name.span.start).unwrap_or(f.name.value))})),"params":self.params(&f.parameter_list)?,"stmts":self.statements(f.body.statements.as_slice())?,"byRef":f.ampersand.is_some(),"returnType":f.return_type_hint.as_ref().map(|h|self.hint(&h.hint)).transpose()?,"attrGroups":self.attrs(&f.attribute_lists)?})),span.start.offset),
            Statement::Expression(e) => self.node("Stmt_Expression",span,json_move!({"expr":self.expr(e.expression)?})),
            Statement::Return(r) => self.node("Stmt_Return",span,json_move!({"expr":r.value.map(|e|self.expr(e)).transpose()?})),
            Statement::If(i) => self.node("Stmt_If",span,json_move!({"cond":self.expr(i.condition)?,"stmts":self.statements(i.body.statements())?,"elseifs":i.body.else_if_clauses().into_iter().map(|(cond,stmts)|Ok(self.node("Stmt_ElseIf",cond.span(),json_move!({"cond":self.expr(cond)?,"stmts":self.statements(stmts)?})))).collect::<Result<Vec<_>>>()?,"else":i.body.else_statements().map(|stmts|Ok::<_,String>(self.node("Stmt_Else",span,json_move!({"stmts":self.statements(stmts)?})))).transpose()?})),
            Statement::Foreach(f) => {
                let (target, by_ref) = match f.target.value() { Expression::UnaryPrefix(reference) if reference.operator.is_reference() => (reference.operand, true), target => (target,false) };
                self.node("Stmt_Foreach",span,json_move!({"expr":self.expr(f.expression)?,"stmts":self.statements(f.body.statements())?,"valueVar":self.target(target)?,"keyVar":f.target.key().map(|key|self.expr(key)).transpose()?,"byRef":by_ref}))
            },
            Statement::Try(t) => self.node("Stmt_TryCatch",span,json_move!({"stmts":self.statements(t.block.statements.as_slice())?,"catches":t.catch_clauses.iter().map(|c|Ok(self.node("Stmt_Catch",c.span(),json_move!({"types":self.hint_members(&c.hint,true)?,"var":c.variable.as_ref().map(|v|self.node("Expr_Variable",v.span(),json_move!({"name":text(v.name).trim_start_matches('$')}))),"stmts":self.statements(c.block.statements.as_slice())?})))).collect::<Result<Vec<_>>>()?,"finally":t.finally_clause.as_ref().map(|f|Ok::<_,String>(self.node("Stmt_Finally",f.span(),json_move!({"stmts":self.statements(f.block.statements.as_slice())?})))).transpose()?})),
            Statement::While(w) => self.node("Stmt_While",span,json_move!({"cond":self.expr(w.condition)?,"stmts":self.statements(w.body.statements())?})),
            Statement::DoWhile(w) => self.node("Stmt_Do",span,json_move!({"cond":self.expr(w.condition)?,"stmts":self.statements(std::slice::from_ref(w.statement))?})),
            Statement::Enum(e) => self.comments(self.node("Stmt_Enum",span,json_move!({"name":self.identifier(&e.name),"namespacedName":self.node("Name_FullyQualified",e.name.span,json_move!({"name":text(self.names.resolve(&e.name.span.start).unwrap_or(e.name.value))})),"scalarType":e.backing_type_hint.as_ref().map(|h|self.hint(&h.hint)).transpose()?,"implements":e.implements.as_ref().map(|i|i.types.iter().map(|id|self.name(id,false)).collect::<Vec<_>>()).unwrap_or_default(),"stmts":self.members(&e.members)?,"attrGroups":self.attrs(&e.attribute_lists)?})),span.start.offset),
            Statement::For(f) => self.node("Stmt_For",span,json_move!({"init":self.exprs(f.initializations.iter())?,"cond":self.exprs(f.conditions.iter())?,"loop":self.exprs(f.increments.iter())?,"stmts":self.statements(f.body.statements())?})),
            Statement::Switch(s) => {
                let cases = match &s.body { SwitchBody::BraceDelimited(b) => &b.cases, SwitchBody::ColonDelimited(b) => &b.cases };
                self.node("Stmt_Switch",span,json_move!({"cond":self.expr(s.expression)?,"cases":cases.iter().map(|case| Ok(match case {
                    SwitchCase::Expression(c) => self.node("Stmt_Case",case.span(),json_move!({"cond":self.expr(c.expression)?,"stmts":self.statements(c.statements.as_slice())?})),
                    SwitchCase::Default(c) => self.node("Stmt_Case",case.span(),json_move!({"cond":null,"stmts":self.statements(c.statements.as_slice())?})),
                })).collect::<Result<Vec<_>>>()?}))
            },
            Statement::Break(b) => self.node("Stmt_Break",span,json_move!({"num":b.level.map(|e|self.expr(e)).transpose()?})),
            Statement::Continue(c) => self.node("Stmt_Continue",span,json_move!({"num":c.level.map(|e|self.expr(e)).transpose()?})),
            Statement::Echo(e) => self.node("Stmt_Echo",span,json_move!({"exprs":self.exprs(e.values.iter())?})),
            Statement::EchoTag(e) => self.node("Stmt_Echo",span,json_move!({"exprs":self.exprs(e.values.iter())?})),
            Statement::Global(g) => self.node("Stmt_Global",span,json_move!({"vars":g.variables.iter().map(|v|self.variable(v)).collect::<Result<Vec<_>>>()?})),
            Statement::Static(s) => self.node("Stmt_Static",span,json_move!({"vars":s.items.iter().map(|item| { let (var, default) = match item { StaticItem::Abstract(i) => (&i.variable, Value::Null), StaticItem::Concrete(i) => (&i.variable, self.expr(i.value)?) }; Ok(self.node("StaticVar",item.span(),json_move!({"var":self.direct(var),"default":default}))) }).collect::<Result<Vec<_>>>()?})),
            Statement::Unset(u) => self.node("Stmt_Unset",span,json_move!({"vars":self.exprs(u.values.iter())?})),
            Statement::Goto(g) => self.node("Stmt_Goto",span,json_move!({"name":self.identifier(&g.label)})),
            Statement::Label(l) => self.node("Stmt_Label",span,json_move!({"name":self.identifier(&l.name)})),
            Statement::HaltCompiler(_) => self.node("Stmt_HaltCompiler",span,json_move!({"remaining":&self.source[span.end.offset as usize..]})),
            _ => return Err(format!("Unsupported native syntax: statement {stmt}")),
        };
        Ok(Some(value))
    }
    fn members(&self, members: &Sequence<'_, ClassLikeMember<'_>>) -> Result<Vec<Value>> {
        members.iter().map(|member| {
            let span = member.span();
            Ok(match member {
                ClassLikeMember::Method(m) => self.comments(self.node("Stmt_ClassMethod",span,json_move!({"name":self.identifier(&m.name),"flags":self.flags(&m.modifiers),"params":self.params(&m.parameter_list)?,"stmts":match &m.body { MethodBody::Concrete(b) => Some(self.statements(b.statements.as_slice())?), _ => None },"byRef":m.ampersand.is_some(),"returnType":m.return_type_hint.as_ref().map(|h|self.hint(&h.hint)).transpose()?,"attrGroups":self.attrs(&m.attribute_lists)?})),span.start.offset),
                ClassLikeMember::Property(Property::Plain(p)) => self.node("Stmt_Property",span,json_move!({"flags":self.flags(&p.modifiers),"type":p.hint.as_ref().map(|h|self.hint(h)).transpose()?,"attrGroups":self.attrs(&p.attribute_lists)?,"props":p.items.iter().map(|item| { let (var,default) = match item { PropertyItem::Abstract(p) => (&p.variable,Value::Null),PropertyItem::Concrete(p) => (&p.variable,self.expr(p.value)?) }; Ok(self.node("PropertyItem",item.span(),json_move!({"name":self.node("VarLikeIdentifier",var.span(),json_move!({"name":text(var.name).trim_start_matches('$')})),"default":default}))) }).collect::<Result<Vec<_>>>()?})),
                ClassLikeMember::Constant(c) => self.node("Stmt_ClassConst",span,json_move!({"flags":self.flags(&c.modifiers),"type":c.hint.as_ref().map(|h|self.hint(h)).transpose()?,"attrGroups":self.attrs(&c.attribute_lists)?,"consts":c.items.iter().map(|item| Ok(self.node("Const",item.span(),json_move!({"name":self.identifier(&item.name),"value":self.expr(item.value)?})))).collect::<Result<Vec<_>>>()?})),
                ClassLikeMember::TraitUse(t) => {
                    let traits=t.trait_names.iter().map(|id|self.name(id,false)).collect::<Vec<_>>();
                    let adaptations=match &t.specification {
                        TraitUseSpecification::Abstract(_) => vec![],
                        TraitUseSpecification::Concrete(c) => c.adaptations.iter().map(|a| match a {
                            TraitUseAdaptation::Precedence(a) => self.node("Stmt_TraitUseAdaptation_Precedence",a.span(),json_move!({"trait":self.name(&a.method_reference.trait_name,false),"method":self.identifier(&a.method_reference.method_name),"insteadof":a.trait_names.iter().map(|id|self.name(id,false)).collect::<Vec<_>>()})),
                            TraitUseAdaptation::Alias(a) => {
                                let (trait_,method)=match &a.method_reference { TraitUseMethodReference::Identifier(id) => (Value::Null,self.identifier(id)),TraitUseMethodReference::Absolute(r) => (self.name(&r.trait_name,false),self.identifier(&r.method_name)) };
                                let modifier=a.modifier.as_ref().map(|m|match m {Modifier::Public(_) =>1,Modifier::Protected(_) =>2,Modifier::Private(_) =>4,_=>0});
                                self.node("Stmt_TraitUseAdaptation_Alias",a.span(),json_move!({"trait":trait_,"method":method,"newModifier":modifier,"newName":a.alias.as_ref().map(|id|self.identifier(id))}))
                            }
                        }).collect(),
                    };
                    self.node("Stmt_TraitUse",span,json_move!({"traits":traits,"adaptations":adaptations}))
                },
                ClassLikeMember::EnumCase(c) => {
                    let (name, value) = match &c.item { EnumCaseItem::Unit(i) => (&i.name, Value::Null), EnumCaseItem::Backed(i) => (&i.name, self.expr(i.value)?) };
                    self.node("Stmt_EnumCase",span,json_move!({"name":self.identifier(name),"expr":value,"attrGroups":self.attrs(&c.attribute_lists)?}))
                },
                _ => return Err(format!("Unsupported native syntax: class member {member}")),
            })
        }).collect()
    }
}

pub fn parse(source: &str) -> Result<Vec<Value>> {
    if source.len() > 8 * 1024 * 1024 {
        return Err("Native syntax source exceeds 8 MiB.".into());
    }
    let arena = LocalArena::new();
    let program = parse_file_content(&arena, FileId::new(b"snapshot.php"), source.as_bytes());
    if program.has_errors() {
        return Err(format!("PHP parse failed: {:?}", program.errors[0]));
    }
    let names = NameResolver::new(&arena).resolve(program);
    let trivia = program
        .trivia
        .iter()
        .filter(|t| t.kind.is_comment())
        .map(|t| {
            (
                t.span.start.offset,
                t.span.end.offset,
                text(t.value),
                t.value.starts_with(b"/**"),
            )
        })
        .collect();
    let lines = std::iter::once(0)
        .chain(
            source
                .as_bytes()
                .iter()
                .enumerate()
                .filter_map(|(i, &byte)| (byte == b'\n').then_some(i + 1)),
        )
        .collect();
    Emitter {
        names: &names,
        source,
        trivia,
        lines,
    }
    .statements(program.statements.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn yield_forms_are_preserved_and_promoted_hooks_are_rejected() {
        let parsed =
            parse("<?php function values(){yield; yield 1; yield 2=>3; yield from [4];}").unwrap();
        let text = serde_json::to_string(&parsed).unwrap();
        assert!(text.contains("Expr_YieldFrom"));
        assert_eq!(text.matches("\"nodeType\":\"Expr_Yield\"").count(), 3);
        assert!(parse("<?php class Hooked {public function __construct(public int $value { get => 1; }) {}}").is_err());
        assert!(parse("<?php class Hooked {public int $value { get => 1; }}").is_err());
    }

    #[test]
    fn modern_and_legacy_constructs_are_emitted() {
        let source = r#"<?php
        namespace Example;
        use Other\{First, Second as Alias};
        enum Status: string implements \JsonSerializable { case On = 'on'; case Off = 'off';
            public function jsonSerialize(): mixed { return match ($this) { self::On => 1, default => 0 }; } }
        final class Consumer {
            public function run(array $items, int $n): void {
                for ($i = 0; $i < $n; ++$i) { if ($i % 2) { continue; } break; }
                switch ($n) { case 1: echo "n=$n {$items[0]}"; break; default: print 'x'; }
                try { First::go(); } catch (Alias | \RuntimeException $e) { unset($items[0]); }
                [$a, [$b]] = $items; $n **= 2; $c = !isset($a) && empty($b) ? (int) @$a : ~$n;
                $o = clone new class { }; static $s = 1; global $g;
                if ($n < 0) { exit(1); }
            }
        }"#;
        let encoded = serde_json::to_string(&parse(source).unwrap()).unwrap();
        for node in [
            "Stmt_Enum",
            "Stmt_EnumCase",
            "Expr_Match",
            "MatchArm",
            "Stmt_For",
            "Stmt_Continue",
            "Stmt_Break",
            "Stmt_Switch",
            "Stmt_Case",
            "Stmt_Echo",
            "Scalar_InterpolatedString",
            "Expr_Print",
            "Expr_Isset",
            "Expr_Empty",
            "Expr_Cast_Int",
            "Expr_ErrorSuppress",
            "Expr_BitwiseNot",
            "Expr_AssignOp_Pow",
            "Expr_List",
            "Stmt_Unset",
            "Expr_Clone",
            "Stmt_Static",
            "Stmt_Global",
            "Expr_Exit",
            "Expr_PreInc",
        ] {
            assert!(
                encoded.contains(&format!("\"nodeType\":\"{node}\"")),
                "missing {node}"
            );
        }
        // Multi-catch is a flat list of names, as php-parser's NameResolver expects.
        assert!(
            encoded
                .contains(r#""types":[{"name":"Other\\Second","nodeType":"Name_FullyQualified""#)
        );
        assert!(encoded.contains(r#""name":"RuntimeException","nodeType":"Name_FullyQualified""#));
        assert!(!encoded.contains("UnionType"));
    }

    #[test]
    fn out_of_range_integer_is_not_rewritten_as_a_proven_guard() {
        assert!(parse("<?php final class Counter { function run(int $n): void { if ($n <= 0) return; $this->run($n - 18446744073709551615); } }").is_err());
    }
    #[test]
    fn closure_body_and_canonical_declarations_are_preserved() {
        let nodes=parse("<?php namespace Example; final class Consumer { function make(): void { $f = function () { Worker::run(); }; } }").unwrap();
        let encoded = serde_json::to_string(&nodes).unwrap();
        assert!(encoded.contains("Expr_Closure"));
        assert!(encoded.contains("Expr_StaticCall"));
        assert!(encoded.contains("Example\\\\Consumer"));
    }
}
