# Changelog

## 1.4.0 — 2027-01-01

- **Requires Mago 1.70 or later** (`^1.70`, previously `^1.50`). Tested with 1.70.0 and 1.74.1.
- **The analysis is almost twice as fast** (4.1 s → 2.2 s on a synthetic 3,600-file project, where Mago alone takes 1.3 s): files without a constructor, or without `#[Target]` where only that matters, are no longer parsed. Reports are unchanged.
- Register `#[Required]` methods as class initializers. Mago no longer reports `missing-constructor` or `uninitialized-property` for properties that Symfony sets through them, including setters from traits.
- Document `[linter.rules]` for `no-hardcoded-secret`: Mago configures `enabled`, `level` and `exclude` of extension rules natively.
- Add a `mago language-server` regression test.
- Shared engine 0.5.0 (assets from Architecture Graph v1.5.0), built on the Mago 1.74.1 parser. It uses its own cache directory; update all companion packages together (Architecture Graph 1.5.0, Doctrine Query Budget 1.3.0, Symfony Wiring 1.4.0).
- The native parser accepts PHP 8.6 partial application placeholders (`f(?, $a)`, `f(name: ?)`). Such a file was reported as incomplete before. The same holds for `clone(object: $a)`, non-ASCII heredoc labels and other syntax that Mago fixed up to 1.74.1.
- **No macOS binaries any more.** On a Mac, build the engine once with `bin/install-native.php --build` (needs Rust); all three extensions use the result. This also works on Linux. The error for a missing binary names the command.
- Checks, builds and releases run locally with `tools/check.sh`, `tools/build-engine.sh` and `tools/release.sh`; the GitHub Actions workflows are removed. `tools/docker.sh` runs them in a container, so only Docker has to be installed.
- GNU Linux binaries need glibc 2.28 or later, whatever machine builds them.

## 1.3.2 — 2026-12-15

- Shared engine 0.4.2 (assets from Architecture Graph v1.4.5). It installs into its own cache directory, so cached 0.4.1 binaries are replaced; update all companion packages together (Architecture Graph 1.4.5, Doctrine Query Budget 1.2.2, Symfony Wiring 1.3.2).
- Native engine: buffer responses instead of writing them through the 1 KiB line buffer, and stop deep-copying results into the response envelope (syntax trees reach PHP about three times faster). Building PHP syntax nodes from the engine is about three times faster (per-class prototypes are cloned instead of reflected per node).
- Native engine: build syntax trees by moving subtrees instead of re-serializing every nested node (about a third less engine work; emitted syntax trees are byte-identical), and add the shared engine's batched, parallel source indexing and query-budget optimizations used by Doctrine Query Budget.

## 1.3.1 — 2026-12-08

- Shared engine 0.4.1 (assets from Architecture Graph v1.4.1): the native syntax frontend now emits enums, `match`, `for`/`switch`, `echo` and language constructs, casts, all operators, interpolated strings/heredocs, anonymous classes, list destructuring and more. Engine 0.4.0 rejected such files as "PHP parse failed".
- Multi-catch no longer crashes php-parser's `NameResolver`; a source that is not valid UTF-8 is rejected for that file only instead of breaking the shared engine session.
- Query budget: evaluate every `match` arm, count `echo` expressions, invalidate list-destructured variables and treat `exit` as a terminating branch.
- Engine 0.4.1 installs into its own cache directory, so cached 0.4.0 binaries are replaced. Update all companion packages together (Architecture Graph 1.4.1, Doctrine Query Budget 1.2.1, Symfony Wiring 1.3.1).
- Add `tests/native-ast-parity.php`, which compares the native AST with php-parser, to CI.

## 1.3.0 — 2026-11-09

- Publish the 1.3.0-RC1 functionality as a stable release: sanitized compiled hook tags in container schema 3, exact hook method targets and registration uncertainty, and shared engine 0.4.0.
- Security: update `symfony/yaml`, `symfony/config` and `symfony/filesystem` to 7.4.23 (GHSA-hwfg-qwvh-2wfx, GHSA-5jff-8h8q-r5qx, GHSA-6prc-h956-hxjq) and require `symfony/yaml` `^7.4.23 || ^8.1.11`.
- Engine 0.4.0 binaries are installed from the stable Architecture Graph v1.4.0 assets after checksum verification; update all engine-0.4.0 adapters together in a shared worker.

## 1.3.0-RC1 — pending project validation

- Preserve sanitized compiled hook tags in optional container schema 3, retain schema 2 compatibility, and expose exact hook method targets plus registration uncertainty.
- Synchronize shared engine 0.4.0 and its separate cache with the Doctrine Query Budget callback-effects candidate.
- Preserve extension-specific policy behavior and add shared callback/evaluation-order regression tests.
- Until candidate release assets exist, use a matching local/CI engine through `MAGO_NATIVE_ENGINE`; update all three adapters together in a shared worker.

## 1.2.2 — 2026-10-13

- Add statically linked Linux musl binaries and SHA-256 checksums for x86_64 and aarch64/arm64.
- Automatically detect the loaded libc; use separate musl cache paths and a static musl fallback when libc is unknown.
- Validate ELF architecture and absence of dynamic loader/shared-library dependencies; execute fixture parity tests natively and PHP runtime checks in Alpine for both architectures.
- Preserve engine 0.3.0 and use Architecture Graph 1.3.2 as the shared asset source.

## 1.2.1 — 2026-10-13

- Add Linux aarch64/arm64 release binaries and SHA-256 checksums, with automatic shared-cache installation.
- Build and run the complete extension fixture suite on native Linux ARM runners with minimum and latest supported Mago; validate uploaded executable architecture.
- Preserve engine 0.3.0 and existing analysis behavior; use the stable Architecture Graph 1.3.1 assets for shared downloads.

## 1.2.0 — 2026-10-13

- Publish the tested RC3 functionality as a stable release with Rust engine 0.3.0 as the default computational backend.
- Download verified Linux x86_64 and macOS arm64/x86_64 engine assets from the stable Architecture Graph 1.3.0 release.
- Preserve corrected callable binding, real recursion checks, conservative higher-order query bounds and opt-in native tracing.

## 1.2.0-RC3 — pending validation

- Fix false query-budget recursion and query counts caused by executing first-class callable targets during binding. Preserve binding-expression effects, actual recursive-call detection and incomplete higher-order bounds.
- Use engine 0.3.0 and its separate cache so the corrected evaluator is selected; synchronize the shared kernel across all three extensions.

- Add an operator-selected native trace file so recursion paths survive Mago worker stderr capture; preserve the shared engine adapter across all three extensions.

## 1.2.0-RC2 — pending validation

- Make Rust the default computational backend; require a compatible engine and remove automatic PHP grammar fallback.
- Install verified platform assets into one shared cache and provide offline/preinstall controls.
- Test Linux and both macOS architectures, default selection and complete reference-report parity.
- Add opt-in recursion traces and neutral delegation regressions; project-specific parity investigation remains pending.

## 1.2.0-RC1 — 2026-10-12

- Add an opt-in shared Rust computational backend selected by `MAGO_NATIVE_ENGINE`, retaining the version-matched PHP SDK adapter.
- Verify native strict mode and complete fixture-report parity in CI against the minimum and latest supported Mago versions.
- See `NATIVE_BACKEND.md` for migrated components, bounded transport, compatibility fallback and platform status.

## 1.1.2 — 2026-10-12

- Allow Mago >=1.50.0,<2.0.0 instead of restricting dependencies to the 1.50 minor series.
- Use a major-version pin in executable Mago configurations and test the supported API floor plus latest compatible 1.x in CI.

## 1.1.1

- Accept sanitized compiled-container references up to 64 MiB in the exporter and loader, matching the existing raw-view input limit for large Symfony applications.
- Include the exporter's trailing newline in its output-size budget and distinguish empty/unreadable references from oversized ones.
- Preserve schema validation, service/alias counts, constructor-argument limits and linked-path rejection.

## 1.1.0

- Add an opt-in independent configuration security companion with native PHP lint rule `byte-kitsune/symfony-wiring/no-hardcoded-secret`.
- Permit complete Symfony environment placeholders, including processor parameters and null fallbacks, while retaining findings for literal credentials and mixed/malformed placeholders.
- Expose bounded, non-executing PHP/YAML source inspection with exact byte positions and explicit incomplete results for unsupported constructs.
- Add conservative static companion-registration inspection for integrations and keep credential values out of diagnostic messages.
- Existing Symfony wiring registrations and container-reference behavior remain compatible.
