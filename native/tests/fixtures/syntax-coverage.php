<?php

declare(strict_types=1);

namespace Fixture\Coverage;

use Fixture\Contracts\{Handler, Mapper as BaseMapper};
use InvalidArgumentException as Invalid;

enum Status: string implements BaseMapper
{
    case Active = 'active';
    case Archived = 'archived';

    public const DEFAULT = self::Active;

    public function label(): string
    {
        return match ($this) {
            self::Active, self::Archived => ucfirst($this->value),
        };
    }
}

enum Flag
{
    case On;
    case Off;
}

/** Exercises every construct the native frontend must emit. */
final class Coverage implements Handler
{
    private static int $calls = 0;

    public function run(array $items, ?object $target, int|string|null $key): mixed
    {
        static $cache = [], $hits;
        global $legacyConfig;
        $count = 0;
        for ($i = 0, $n = count($items); $i < $n; ++$i, $count++) {
            if ($i % 2 === 0) {
                continue;
            }
            if ($i > 10) {
                break 1;
            }
        }
        switch ($key) {
            case 'a':
            case 1:
                echo 'one', PHP_EOL;
                break;
            default:
                print "key {$key} and $count items\n";
        }
        $label = match (true) {
            $count > 3 => 'many',
            default => 'few',
        };
        $count += 1; $count -= 1; $count *= 2; $count /= 2; $count %= 7; $count **= 2;
        $label .= '!'; $count &= 3; $count |= 4; $count ^= 1; $count <<= 1; $count >>= 1; $label ??= 'x';
        $mask = ~$count & 0xff | 1 ^ 2 << 1 >> 1;
        $cmp = ($count <=> 3) ** 2;
        $logic = $count and $mask or $cmp xor true;
        $casts = [(int) $key, (integer) $key, (bool) $key, (boolean) $key, (float) $key, (double) $key, (string) $key, (array) $key, (object) $key];
        $quiet = @file_get_contents(__FILE__);
        $magic = [__LINE__, __DIR__, __CLASS__, __FUNCTION__, __METHOD__, __NAMESPACE__, __TRAIT__];
        if (isset($items['x'], $items['y']) && !empty($items) || is_null($target)) {
            unset($items['x'], $items['y']);
        }
        $copy = clone $target;
        [$first, [, $second]] = $items;
        list('a' => $alpha, 'b' => $beta) = $items;
        foreach ($items as [$x, $y]) {
            $x .= $y;
        }
        $refs = [&$first, 'k' => &$second];
        $name = 'count';
        $dynamic = $$name;
        $indirect = ${'na' . 'me'};
        $heredoc = <<<TXT
            Hello {$label} and {$items['x']} and $first
            TXT;
        $nowdoc = <<<'TXT'
            plain $text
            TXT;
        $plain = <<<TXT
            nothing to interpolate
            TXT;
        $anonymous = new class ($count) extends Base implements Handler {
            public function __construct(private int $value) {}
        };
        try {
            $this->risky();
        } catch (Invalid | \RuntimeException $error) {
            throw new \LogicException('wrapped', 0, $error);
        } catch (\Throwable) {
            return null;
        } finally {
            self::$calls++;
        }
        if ($target === null) {
            exit(1);
        }
        if ($count < 0) {
            die('negative');
        }
        if ($count > 1000) {
            exit;
        }
        require_once __DIR__ . '/bootstrap.php';
        include 'optional.php';
        return eval('return 1;');
    }

    private function newerSyntax(object $value, string $größe): string
    {
        $text = <<<ÄNDERUNG
            größe $größe $ {$größe}
            ÄNDERUNG;
        return $value instanceof True ? "\X41$größe" : $text;
    }

    private function risky(): void
    {
        goto done;
        done:
        echo 'done';
    }
}
