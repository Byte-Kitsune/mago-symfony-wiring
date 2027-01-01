<?php

declare(strict_types=1);

// Compares the native syntax frontend with nikic/php-parser for the given files.
// Usage: php tests/native-ast-parity.php FILE...   (exit 1 on any difference)

require dirname(__DIR__) . '/vendor/autoload.php';
require_once dirname(__DIR__) . '/src/NativeEngine.php';
require_once dirname(__DIR__) . '/src/NativeParser.php';
require_once dirname(__DIR__) . '/src/NativeRuntime.php';

use PhpParser\Node;
use PhpParser\NodeTraverser;
use PhpParser\NodeVisitor\NameResolver;

// Attributes and representation details the analyzers never read.
// Stmt_Nop only carries trailing comments (php-parser) or empty `;` statements.
const IGNORED = ['Stmt_Use', 'Stmt_GroupUse', 'Stmt_InlineHTML', 'Stmt_Nop'];

function shape(mixed $value, bool $function = false): mixed
{
    if (is_array($value)) {
        $result = [];
        foreach ($value as $item) {
            if ($item instanceof Node && in_array($item->getType(), IGNORED, true)) continue;
            $result[] = shape($item);
        }
        return $result;
    }
    if (!$value instanceof Node) return $value;
    if ($value instanceof Node\Name) return [$value->getType() === 'Name' ? 'Name' : 'Name_FullyQualified', $value->toString(), $function ? $value->getAttribute('namespacedName')?->toString() : null];
    $result = ['@' => $value->getType()];
    if ($value instanceof Node\Stmt\ClassLike || $value instanceof Node\Stmt\Function_ || $value instanceof Node\Const_) $result['namespacedName'] = ($value->namespacedName ?? null)?->toString();
    foreach ($value->getSubNodeNames() as $name) {
        if ($name === 'namespacedName') continue;
        $result[$name] = shape($value->$name, $name === 'name' && $value instanceof Node\Expr\FuncCall);
    }
    return $result;
}

function diff(mixed $native, mixed $reference, string $path, array &$out): void
{
    if (count($out) >= 20) return;
    if (is_array($native) && is_array($reference)) {
        foreach (array_unique([...array_keys($native), ...array_keys($reference)]) as $key) {
            diff($native[$key] ?? '<missing>', $reference[$key] ?? '<missing>', $path . '/' . $key, $out);
        }
        return;
    }
    if ($native !== $reference) $out[] = "{$path}: native=" . json_encode($native) . ' reference=' . json_encode($reference);
}

$failed = 0;
$reference = (new PhpParser\ParserFactory())->createForNewestSupportedVersion();
foreach (array_slice($argv, 1) as $file) {
    $source = file_get_contents($file);
    try {
        $expected = $reference->parse($source);
    } catch (PhpParser\Error) {
        continue; // Not valid PHP for the reference parser either.
    }
    $resolve = static fn (array $nodes): array => (new NodeTraverser(new NameResolver()))->traverse($nodes);
    try {
        // Names must already be resolved: the analyzers use the native tree as it is.
        $native = shape((new ByteKitsune\MagoNative\Parser())->parse($source));
    } catch (Throwable $error) {
        echo "FAIL {$file}: native: ", $error->getMessage(), "\n";
        ++$failed;
        continue;
    }
    $differences = [];
    diff($native, shape($resolve($expected)), '', $differences);
    if ($differences === []) continue;
    ++$failed;
    echo "FAIL {$file}\n  ", implode("\n  ", $differences), "\n";
}
echo $failed === 0 ? "native AST parity: ok\n" : "native AST parity: {$failed} file(s) differ\n";
exit($failed === 0 ? 0 : 1);
