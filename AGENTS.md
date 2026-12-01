# SSAL agent instructions

Run the Guest OS while the Android Host OS stays running.

## Host security

Guest processes must never access the Host's Gatekeeper, Weaver, KeyMint, or Keymaster HALs, TEE or Secure World interfaces, or credential and key storage. Fail closed on any violation and force a reboot if recovery is impossible.

### SELinux

- The active kernel policy may gain Guest-specific types, domains, attributes, and access or transition rules. Preserve all existing Host SELinux rules, types, and security constraints. Never remove, overwrite, weaken, or disable them.
- KernelSU cannot remove dynamically added policy. Reuse or update existing Guest policy without trying to delete and recreate it.
- When changing Guest policy generation, bump `VERSION` in `src/guest/selinux/mod.rs` to regenerate cached `plan.json` files.

## Build and validate

- Build with `bun run build`. On Windows, run WSL or WSLc build commands outside the sandbox. Use the JDK configured by `JAVA_HOME`.
- Validate incrementally and prioritize the Guest's first boot. Continue unaffected work while investigating unverified risks.
- After validation, delete only temporary userdata copies created by the task, such as `.userdata-*.img`. Preserve the profile's `userdata.img`.

## Searches and file reads

- Locate relevant files or lines with `rg -l` or `rg -n` before reading. Read only files in the direct call chain or files you will edit. Avoid speculative batch reads and inspect at most three unconfirmed files in parallel per turn.
- For files over 200 lines, read only relevant ranges of up to 200 lines at a time. Keep search, listing, and diff output to about 60 lines by default.
- Skip `vendor/` and `node_modules/` unless explicitly asked to inspect them.

## Delegation and logs

- Use `gpt-6-luna` for subagents unless the user explicitly requests another model. If Luna is unavailable, work directly.
- When Luna is available, delegate cleanup and bulk logcat, dmesg, and AVC analysis. Filter logs locally first and return concise findings with timestamps, source paths, and line numbers where available. Load full raw logs into the main context only if explicitly requested.
