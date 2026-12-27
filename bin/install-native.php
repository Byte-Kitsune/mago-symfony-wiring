<?php

declare(strict_types=1);

// Without options: download the release binary. --build: compile it on this machine (Linux or macOS, needs Rust).
require_once dirname(__DIR__) . '/src/NativeRuntime.php';

use ByteKitsune\MagoNative\Runtime;

const RUST = '1.100.0';

$options = array_slice($argv, 1);
if ($options === []) {
    fwrite(STDOUT, Runtime::install() . PHP_EOL);
    exit(0);
}
if ($options !== ['--build']) {
    fwrite(STDERR, 'Usage: php install-native.php [--build]' . PHP_EOL);
    exit(2);
}

$found = static fn(string $command): bool => trim((string) shell_exec('command -v ' . $command)) !== '';
if (!$found('cargo')) {
    fwrite(STDERR, 'Rust ' . RUST . ' or later is required. Install it from https://rustup.rs and run this command again.' . PHP_EOL);
    exit(1);
}
$target = sys_get_temp_dir() . '/mago-extension-engine-build-' . bin2hex(random_bytes(8));
$path = null;
try {
    // rustup fetches the exact toolchain; a plain cargo has to be recent enough itself.
    passthru(sprintf(
        'cargo %s build --release --locked --manifest-path %s --target-dir %s 1>&2',
        $found('rustup') ? '+' . RUST : '',
        escapeshellarg(dirname(__DIR__) . '/native/Cargo.toml'),
        escapeshellarg($target),
    ), $status);
    if ($status === 0) $path = Runtime::installBuild($target . '/release/mago-extension-engine');
} finally {
    if (is_dir($target)) exec('rm -rf ' . escapeshellarg($target));
}
if ($path === null) {
    fwrite(STDERR, 'The native engine could not be built.' . PHP_EOL);
    exit(1);
}
fwrite(STDOUT, $path . PHP_EOL);
