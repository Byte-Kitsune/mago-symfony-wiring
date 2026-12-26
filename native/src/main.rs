use mago_extension_engine::analyze;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{self, BufRead, Read, Write},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    op: String,
    source: Option<String>,
    adjacency: Option<std::collections::BTreeMap<String, Vec<String>>>,
    program: Option<mago_extension_engine::budget::Program>,
    models: Option<std::collections::BTreeMap<String, Value>>,
    class: Option<String>,
    method: Option<String>,
    function: Option<String>,
    file: Option<String>,
    bindings: Option<std::collections::BTreeMap<String, String>>,
    constructor_bindings: Option<
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, Option<String>>>,
    >,
    #[serde(default)]
    assume_scalar: bool,
    start: Option<String>,
    limit: Option<usize>,
    #[serde(default)]
    transitive: bool,
    session: Option<String>,
    nodes: Option<Vec<Value>>,
    hook_contracts: Option<Vec<String>>,
    sources: Option<Vec<SourceInput>>,
    release: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceInput {
    file: String,
    source: String,
}

const MAX_BATCH_SOURCES: usize = 512;

/// Parse independent sources on all available cores; results keep the input order.
type ParsedSource = Result<(Vec<Value>, Vec<(i64, i64)>), String>;

fn parse_parallel(sources: &[SourceInput]) -> Vec<ParsedSource> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, 8)
        .min(sources.len().max(1));
    let chunk = sources.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let workers: Vec<_> = sources
            .chunks(chunk)
            .map(|part| {
                let worker = scope.spawn(move || {
                    part.iter()
                        .map(|input| {
                            mago_extension_engine::syntax::parse(&input.source).map(|nodes| {
                                let candidates =
                                    mago_extension_engine::budget::type_candidates(&nodes);
                                (nodes, candidates)
                            })
                        })
                        .collect::<Vec<_>>()
                });
                (part.len(), worker)
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|(len, worker)| {
                worker
                    .join()
                    .unwrap_or_else(|_| vec![Err("Native syntax worker failed.".into()); len])
            })
            .collect()
    })
}

type ProjectSession = (
    mago_extension_engine::budget::Program,
    std::collections::BTreeMap<String, String>,
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, Option<String>>>,
    // Expression metadata from the PHP host for this session's immutable analysis snapshot.
    HashMap<(String, i64, i64), Value>,
    // Estimates shared by all entrypoints of the session; cleared whenever the program changes.
    mago_extension_engine::budget::Memo,
);

const MAX_METADATA_ENTRIES: usize = 1_000_000;
const MAX_CALLBACK_REPLY_BYTES: u64 = 16 * 1024 * 1024;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("mago-extension-engine {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let mut cache: HashMap<[u8; 32], (Value, usize)> = HashMap::new();
    let mut bytes = 0usize;
    let mut hits = 0usize;
    let mut sessions: std::collections::BTreeMap<String, ProjectSession> =
        std::collections::BTreeMap::new();
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    // Responses are flushed explicitly; the default line buffer would split them into 1 KiB writes.
    let mut output = io::BufWriter::with_capacity(1 << 20, stdout.lock());
    loop {
        let mut line = String::new();
        let count = input.by_ref().take(64 * 1024 * 1024).read_line(&mut line)?;
        if count == 0 {
            break;
        }
        let result = if !line.ends_with('\n') {
            json!({"error":"Request exceeds transport limit or is truncated."})
        } else {
            match serde_json::from_str::<Request>(&line) {
                Ok(request) if request.op == "info" => {
                    json!({"schema":"1","result":{"version":env!("CARGO_PKG_VERSION"),"protocol":"1"}})
                }
                Ok(request) if request.op == "ast" => {
                    let source = request.source.ok_or("Missing AST source")?;
                    match mago_extension_engine::syntax::parse(&source) {
                        Ok(nodes) => envelope(Value::from(nodes)),
                        Err(error) => json!({"schema":"1","error":error}),
                    }
                }
                Ok(request) if request.op == "init-budget" => {
                    // Editors keep the worker alive, so the host names the snapshots it no longer holds.
                    for released in request.release.unwrap_or_default() {
                        sessions.remove(&released);
                    }
                    let session = request.session.unwrap_or_else(|| "legacy".into());
                    if sessions.len() >= 16 && !sessions.contains_key(&session) {
                        return Err("Native project session limit reached".into());
                    }
                    sessions.insert(
                        session,
                        (
                            request.program.ok_or("Missing program")?,
                            request.bindings.unwrap_or_default(),
                            request.constructor_bindings.unwrap_or_default(),
                            HashMap::new(),
                            HashMap::new(),
                        ),
                    );
                    json!({"schema":"1","result":{}})
                }
                Ok(request) if request.op == "framework-hook-classes" => {
                    let session = request.session.unwrap_or_else(|| "legacy".into());
                    let (program, _, _, _, _) = sessions
                        .get(&session)
                        .ok_or("Missing native project session")?;
                    let contracts = request
                        .hook_contracts
                        .ok_or("Missing framework hook contracts")?;
                    if contracts.len() > 256 {
                        return Err("Framework hook contract limit exceeded".into());
                    }
                    json!({"schema":"1","result":program.framework_hook_classes(&contracts)})
                }
                Ok(request) if request.op == "index-budget-source" => {
                    let source = request.source.ok_or("Missing source")?;
                    let file = request.file.ok_or("Missing source location")?;
                    let session = request.session.unwrap_or_else(|| "legacy".into());
                    let (program, bindings, constructor_bindings, _, memo) = sessions
                        .get_mut(&session)
                        .ok_or("Missing native project session")?;
                    memo.clear();
                    match mago_extension_engine::syntax::parse(&source) {
                        Ok(nodes) => {
                            let metadata =
                                program.index_source(nodes, &file, bindings, constructor_bindings);
                            envelope(Value::from(metadata))
                        }
                        Err(error) => json!({"schema":"1","error":error}),
                    }
                }
                Ok(request) if request.op == "index-budget-sources" => {
                    let sources = request.sources.ok_or("Missing sources")?;
                    if sources.len() > MAX_BATCH_SOURCES {
                        return Err("Native source batch limit exceeded".into());
                    }
                    let session = request.session.unwrap_or_else(|| "legacy".into());
                    let (program, bindings, constructor_bindings, _, memo) = sessions
                        .get_mut(&session)
                        .ok_or("Missing native project session")?;
                    memo.clear();
                    let parsed = parse_parallel(&sources);
                    let mut trees = Vec::with_capacity(parsed.len());
                    let results: Vec<Value> = sources
                        .iter()
                        .zip(parsed)
                        .map(|(input, parsed)| match parsed {
                            Ok((nodes, candidates)) => {
                                let metadata = program.index_nodes(
                                    &nodes,
                                    &input.file,
                                    bindings,
                                    constructor_bindings,
                                    candidates,
                                );
                                trees.push(nodes);
                                json!({"result": metadata})
                            }
                            Err(error) => json!({"error": error}),
                        })
                        .collect();
                    // Releasing large syntax trees is pure work; keep it off the request path.
                    std::thread::spawn(move || drop(trees));
                    envelope(Value::from(results))
                }
                Ok(request) if request.op == "index-budget-nodes" => {
                    let session = request.session.unwrap_or_else(|| "legacy".into());
                    let (program, bindings, constructors, _, memo) = sessions
                        .get_mut(&session)
                        .ok_or("Missing project session")?;
                    memo.clear();
                    let metadata = program.index_source(
                        request.nodes.ok_or("Missing node fallback")?,
                        request.file.as_deref().ok_or("Missing fallback location")?,
                        bindings,
                        constructors,
                    );
                    envelope(Value::from(metadata))
                }
                Ok(request) if request.op.starts_with("add-budget-") => {
                    let models = request.models.ok_or("Missing model batch")?;
                    let session = request.session.unwrap_or_else(|| "legacy".into());
                    let (program, _, _, _, memo) = sessions
                        .get_mut(&session)
                        .ok_or("Missing native project session")?;
                    memo.clear();
                    let target = match request.op.as_str() {
                        "add-budget-methods" => &mut program.methods,
                        "add-budget-traits" => &mut program.trait_methods,
                        "add-budget-functions" => &mut program.functions,
                        _ => return Err("Unknown budget model kind".into()),
                    };
                    if target.len() + models.len() > 1_000_000 {
                        return Err("Native budget method limit exceeded".into());
                    }
                    target.extend(models);
                    json!({"schema":"1","result":{}})
                }
                Ok(request) if request.op == "walk" => {
                    let mut callback = |batch: Value| -> Result<Value, String> {
                        let query = json!({"schema":"1","callback":{"graph_batch":batch}});
                        serde_json::to_writer(&mut output, &query).map_err(|e| e.to_string())?;
                        output.write_all(b"\n").map_err(|e| e.to_string())?;
                        output.flush().map_err(|e| e.to_string())?;
                        loop {
                            let mut response = String::new();
                            input
                                .by_ref()
                                .take(64 * 1024 * 1024)
                                .read_line(&mut response)
                                .map_err(|e| e.to_string())?;
                            if response.is_empty() {
                                return Err("Graph callback disconnected".into());
                            }
                            let response: Value =
                                serde_json::from_str(&response).map_err(|e| e.to_string())?;
                            if let Some(result) = response.get("callback_result") {
                                return Ok(result.clone());
                            }
                            let nested = if response["op"] == "ast" {
                                match mago_extension_engine::syntax::parse(
                                    response["source"].as_str().ok_or("Missing nested source")?,
                                ) {
                                    Ok(nodes) => envelope(Value::from(nodes)),
                                    Err(error) => json!({"schema":"1","error":error}),
                                }
                            } else {
                                return Err("Unsupported nested native operation".into());
                            };
                            serde_json::to_writer(&mut output, &nested)
                                .map_err(|e| e.to_string())?;
                            output.write_all(b"\n").map_err(|e| e.to_string())?;
                            output.flush().map_err(|e| e.to_string())?;
                        }
                    };
                    match mago_extension_engine::graph::walk(
                        request.start.ok_or("Missing graph start")?,
                        request.limit.ok_or("Missing graph depth")?,
                        request.transitive,
                        &mut callback,
                    ) {
                        Ok(result) => json!({"schema":"1","result":result}),
                        Err(error) => json!({"schema":"1","error":error}),
                    }
                }
                Ok(request) if request.op == "budget" => {
                    let session = request.session.unwrap_or_else(|| "legacy".into());
                    let (program, _, _, metadata, memo) = sessions
                        .get_mut(&session)
                        .ok_or("Missing native project session")?;
                    let program = &*program;
                    let mut callback = |file: &str, node: &Value| -> Value {
                        let start = node["attributes"]["startFilePos"].as_i64().unwrap_or(-1);
                        let end = node["attributes"]["endFilePos"].as_i64().unwrap_or(-1);
                        if start < 0 || end < start {
                            return Value::Null;
                        }
                        let key = (file.to_owned(), start, end);
                        if let Some(value) = metadata.get(&key) {
                            return value.clone();
                        }
                        // The first query for a file also names every candidate expression of that
                        // file, so the host answers them in one batch. (file, -1, -1) marks the file.
                        let batch_marker = (file.to_owned(), -1, -1);
                        let mut callback_query = json!({"file":file,"start":start,"end":end+1});
                        if !metadata.contains_key(&batch_marker)
                            && let Some(candidates) = program.type_candidates.get(file)
                        {
                            callback_query["prefetch"] = candidates
                                .iter()
                                .filter(|&&(s, e)| (s, e) != (start, end))
                                .map(|&(s, e)| json!([s, e + 1]))
                                .collect();
                            metadata.insert(batch_marker, Value::Null);
                        }
                        let query = json!({"schema":"1","callback":callback_query});
                        if serde_json::to_writer(&mut output, &query).is_err()
                            || output.write_all(b"\n").is_err()
                            || output.flush().is_err()
                        {
                            return Value::Null;
                        }
                        let mut response = String::new();
                        if input
                            .by_ref()
                            .take(MAX_CALLBACK_REPLY_BYTES)
                            .read_line(&mut response)
                            .is_err()
                        {
                            return Value::Null;
                        }
                        let Some(mut value) = serde_json::from_str::<Value>(&response)
                            .ok()
                            .and_then(|mut reply| {
                                reply.get_mut("callback_result").map(Value::take)
                            })
                        else {
                            return Value::Null;
                        };
                        if metadata.len() >= MAX_METADATA_ENTRIES {
                            metadata.clear();
                        }
                        // Batched answers arrive as [start, exclusive end, object, scalar].
                        if let Some(Value::Array(prefetched)) = value
                            .as_object_mut()
                            .and_then(|reply| reply.remove("prefetched"))
                        {
                            for entry in prefetched {
                                if let (Some(s), Some(e)) = (entry[0].as_i64(), entry[1].as_i64())
                                    && e > s
                                {
                                    metadata.insert(
                                        (file.to_owned(), s, e - 1),
                                        json!({"object":entry[2],"scalar":entry[3]}),
                                    );
                                }
                            }
                        }
                        metadata.insert(key, value.clone());
                        value
                    };
                    let mut evaluator = mago_extension_engine::budget::Evaluator::new(
                        program,
                        request.assume_scalar,
                        &mut callback,
                    )
                    .with_memo(memo);
                    let estimate = if let Some(function) = request.function {
                        evaluator.function(&function, &[])
                    } else {
                        evaluator.method(
                            request.class.as_deref().unwrap_or(""),
                            request.method.as_deref().unwrap_or(""),
                            &[],
                        )
                    };
                    if std::env::var("MAGO_NATIVE_TRACE").as_deref() == Ok("1") {
                        for path in &evaluator.recursion_paths {
                            eprintln!("native-recursion-trace: {}", serde_json::to_string(path)?);
                        }
                    }
                    json!({"schema":"1","result":estimate})
                }
                Ok(request) if request.op == "cycles" => {
                    match request
                        .adjacency
                        .and_then(|graph| mago_extension_engine::cycles::find(graph).ok())
                    {
                        Some(result) => json!({"schema":"1","result":result}),
                        None => json!({"schema":"1","error":"Invalid or oversized cycle graph."}),
                    }
                }
                Ok(request) if request.op == "stats" => {
                    json!({"schema":"1","result":{"cached_sources":cache.len(),"cache_bytes":bytes,"cache_hits":hits}})
                }
                Ok(request) if request.op == "analyze" => match request.source {
                    Some(source) => {
                        let key: [u8; 32] = Sha256::digest(source.as_bytes()).into();
                        if let Some((value, _)) = cache.get(&key) {
                            hits += 1;
                            json!({"schema":"1","result":value})
                        } else {
                            match analyze(&source) {
                                Ok(record) => {
                                    let value = serde_json::to_value(record)?;
                                    let size = serde_json::to_vec(&value)?.len();
                                    if size <= 64 * 1024 * 1024 {
                                        if bytes + size > 64 * 1024 * 1024 || cache.len() >= 4096 {
                                            cache.clear();
                                            bytes = 0;
                                        }
                                        cache.insert(key, (value.clone(), size));
                                        bytes += size;
                                    }
                                    envelope(value)
                                }
                                Err(error) => json!({"schema":"1","error":error}),
                            }
                        }
                    }
                    None => json!({"schema":"1","error":"Missing source snapshot."}),
                },
                Ok(_) => json!({"schema":"1","error":"Unknown operation."}),
                Err(error) => json!({"schema":"1","error":format!("Invalid request: {error}")}),
            }
        };
        serde_json::to_writer(&mut output, &result)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
    Ok(())
}

/// Wraps a result without the deep copy `json!` makes of embedded values.
fn envelope(result: Value) -> Value {
    let mut object = serde_json::Map::with_capacity(2);
    object.insert("schema".into(), Value::from("1"));
    object.insert("result".into(), result);
    Value::Object(object)
}
