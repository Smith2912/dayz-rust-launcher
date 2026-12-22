# Contributing to DayZ Rust Launcher

Read the [code of conduct](CODE_OF_CONDUCT.md). Use [private vulnerability reporting](SECURITY.md) for security issues.

## Reproduce a problem

Search [open issues](https://github.com/Smith2912/dayz-rust-launcher/issues) first. Include your launcher version, Windows and DayZ builds, the exact steps you took and the result. For mod setup issues, add the advertised count, overflow status and where setup stopped. Share only the relevant redacted log lines.

## Prepare a pull request

Fork the repository and branch from `main`. Use stable Rust for Windows x64 MSVC, the Visual Studio C++ build tools and a Windows SDK. From the project root run

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1 -Release
cargo test --locked --release --bin dayz-launcher-rs
```

Keep changes focused. Add regression coverage and explain the behavior you checked. Use synthetic data and documentation-only IPs in fixtures. Keep live tests opt-in and say whether they access Steam, download items, or start the game. For UI changes include the window size and a redacted screenshot if possible.

## Project boundaries

- Submit original code. Keep game binaries, extracted art, decompiled source, Workshop content and third-party runtime DLLs out of Git.
- Keep account data, passwords, signing keys, private server details, logs and local build output private.
- Preserve the selected preset when joining a server. Incomplete requirements need a clear review path. Verification must finish before launch.
- Do not change subscriptions, join public servers, or publish peer data in unattended tests.

Unless explicitly stated otherwise, contributions are offered under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at the recipient's choice.
