<?php

declare(strict_types=1);

namespace ByteKitsune\MagoNative;

/** Compatibility facade; tokenization and parsing run in the Rust engine. */
final class Parser
{
    private static array $reflections = [];
    public static int $nativeParses = 0;
    public static int $fallbackParses = 0;

    public static function create(): object
    {
        return Engine::enabled() ? new self() : (new \PhpParser\ParserFactory())->createForNewestSupportedVersion();
    }

    public function parse(string $source): array
    {
        $nodes = Engine::ast($source);
        ++self::$nativeParses;
        return self::hydrate($nodes);
    }

    /** Builds the nodes of one Engine::asts() reply. */
    public static function fromReply(string $reply): array
    {
        $nodes = Engine::decodeAst($reply);
        ++self::$nativeParses;
        return self::hydrate($nodes);
    }

    public static function hydrate(mixed $value): mixed
    {
        if (!is_array($value)) return $value;
        if (isset($value['_comment'])) {
            $class = $value['_comment'] === 'Doc' ? \PhpParser\Comment\Doc::class : \PhpParser\Comment::class;
            return new $class($value['text'], $value['startLine'], $value['startFilePos'], -1, $value['endLine'], $value['endFilePos']);
        }
        if (!isset($value['nodeType'])) {
            foreach ($value as $key => $child) if (is_array($child)) $value[$key] = self::hydrate($child);
            return $value;
        }
        $type = $value['nodeType'];
        if (!is_string($type)) throw new \RuntimeException('Invalid native syntax record.');
        [$prototype, $public] = self::$reflections[$type] ??= self::schema($type);
        $node = clone $prototype;
        foreach ($value as $key => $child) {
            if ($key === 'nodeType' || $key === 'attributes' || $key === '@') continue;
            if (!isset($public[$key])) throw new \RuntimeException('Invalid native node field: ' . $type . '::' . $key);
            $node->$key = is_array($child) ? self::hydrate($child) : $child;
        }
        $position = $value['@'] ?? null;
        $node->setAttributes($position === null
            ? self::hydrate($value['attributes'] ?? [])
            : ['startFilePos' => $position[0], 'endFilePos' => $position[1], 'startLine' => $position[2], 'endLine' => $position[3]]);
        return $node;
    }

    /** A blank node with public defaults applied, built once per class and cloned for every record. @return array{\PhpParser\Node, array<string, true>} */
    private static function schema(string $type): array
    {
        if (!preg_match('/^[A-Za-z][A-Za-z0-9_]*$/D', $type)) throw new \RuntimeException('Invalid native syntax record.');
        $class = 'PhpParser\\Node\\' . str_replace('_', '\\', $type);
        if (!class_exists($class)) $class .= '_';
        if (!is_subclass_of($class, \PhpParser\Node::class)) throw new \RuntimeException('Unknown native syntax node: ' . $type);
        $reflection = new \ReflectionClass($class);
        $node = $reflection->newInstanceWithoutConstructor();
        $public = [];
        foreach ($reflection->getProperties(\ReflectionProperty::IS_PUBLIC) as $property) if (!$property->isStatic()) $public[$property->getName()] = true;
        foreach ($reflection->getDefaultProperties() as $key => $default) if (isset($public[$key])) $node->$key = self::shareable($default, $class);
        $constructor = $reflection->getConstructor();
        if ($constructor !== null) foreach ($constructor->getParameters() as $parameter) {
            $key = $parameter->getName();
            if ($parameter->isDefaultValueAvailable() && isset($public[$key])) $node->$key = self::shareable($parameter->getDefaultValue(), $class);
        }
        // The engine leaves out fields that are null, false or an empty list.
        foreach ($reflection->getProperties(\ReflectionProperty::IS_PUBLIC) as $property) {
            $declared = $property->getType();
            if ($property->isStatic() || $declared === null) continue;
            $key = $property->getName();
            if ($declared->allowsNull()) $node->$key = null;
            elseif ($declared instanceof \ReflectionNamedType && $declared->getName() === 'array') $node->$key = [];
            elseif ($declared instanceof \ReflectionNamedType && $declared->getName() === 'bool') $node->$key = false;
        }
        return [$node, $public];
    }

    /** Cloning copies properties shallowly, so a default must not be an object shared between nodes. */
    private static function shareable(mixed $default, string $class): mixed
    {
        if (is_object($default)) throw new \RuntimeException('Native syntax node has an object default: ' . $class);
        if (is_array($default)) array_walk_recursive($default, static fn (mixed $item) => self::shareable($item, $class));
        return $default;
    }
}
