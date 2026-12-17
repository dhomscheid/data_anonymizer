# AI Instructions — Rust on SteamOS via Distrobox

This file is for AI assistants (Copilot Chat / DeepSeek). Follow these rules
strictly when suggesting or running commands.

## Environment

- **OS:** SteamOS (Arch-based, **immutable read-only** filesystem).
- **Rust toolchain** (`rustc`, `cargo`, `rust-analyzer`) and the **C linker**
  (`gcc` / `cc`) are installed **inside a Distrobox container named `rust-dev`**,
  **not** on the host.
- **VS Code and Copilot Chat run on the host.**
- The container's home directory is **shared with the host** (`/home/deck`).
  Project files and `~/.gitconfig` are visible from both sides.

## Hard rules

1. **Never run `cargo`, `rustc`, `rustup`, `cargo fmt`, `cargo clippy`, etc.
   directly on the host.** They are not installed there and will fail.
2. **Always prefix every Rust command with `distrobox enter rust-dev --`:**
   ```bash
   distrobox enter rust-dev -- cargo build
   distrobox enter rust-dev -- cargo run
   distrobox enter rust-dev -- cargo test
   distrobox enter rust-dev -- cargo add serde
   distrobox enter rust-dev -- cargo fmt
   distrobox enter rust-dev -- cargo clippy
   ```
3. **Never suggest `sudo pacman -S ...` on the host.** SteamOS is immutable and
   host changes are wiped on the next system update. If a system dependency is
   needed, install it **inside the container**:
   ```bash
   distrobox enter rust-dev -- sudo pacman -S --needed <package>
   ```
4. **Never suggest `steamos-devmode enable`** or any host developer-mode workflow.
   It is not update-safe.
5. **`cargo new NAME` creates a new subfolder `NAME/`.** The project root — the
   folder containing `Cargo.toml` and `src/` — is `NAME/`, not the directory you
   ran `cargo new` from. Cargo commands must run **inside** that folder.
6. **File paths are shared** between host and container. Editing files in VS Code
   is normal. Only *execution* of Rust tools needs the container.
7. The container runs **Arch Linux**; its package manager is `pacman` (invoked
   with `sudo` inside the container).

8. Before you start coding analyze the Message in full and ask questions or unclear points.
9. Suggest a step for step plan before you start and wait for the users approval for the plan.


## Running commands

Preferred form for a single command:

```bash
distrobox enter rust-dev -- cargo run
```

For multiple commands or interactive work, enter the container once:

```bash
distrobox enter rust-dev
# then run cargo ..., cd ..., rustc ..., etc.
```

## Common errors and what to do

| Error / symptom | Cause | Fix |
| :--- | :--- | :--- |
| `error: could not find Cargo.toml in ...` | Working directory is the parent folder, not the project root | `cd` into the project folder, or pass `--manifest-path /path/to/Cargo.toml` |
| `warn: no default linker (cc) was found` | C toolchain missing inside container | `distrobox enter rust-dev -- sudo pacman -S --needed base-devel gcc` |
| `cargo: command not found` (on host) | Ran cargo without Distrobox | Prefix with `distrobox enter rust-dev --` |
| `rust-analyzer` shows errors in VS Code | Host extension can't see container binaries | Binaries are exported to `~/.local/bin`; restart VS Code. If still failing, check settings `rust-analyzer.cargo.path` and `rust-analyzer.server.path` |
| `command not found: distrobox` | Distrobox not on PATH | On SteamOS 3.5+ it is pre-installed; verify with `distrobox version` |

## Distrobox command reference

| Task | Command |
| :--- | :--- |
| Create container (only if missing) | `distrobox create --name rust-dev --image archlinux:latest` |
| Enter container | `distrobox enter rust-dev` |
| Run one command inside | `distrobox enter rust-dev -- <cmd>` |
| List containers | `distrobox list` |
| Stop container | `distrobox stop rust-dev` |
| Remove container | `distrobox rm rust-dev` |

## Quick sanity check before answering

Before suggesting a Rust or build command, ask yourself:

> "Does this run on the **host** or in the **container**?"

If it is `cargo`, `rustc`, `rustup`, `gcc`, `cc`, `make`, or any build tool →
it must run **in the container**, prefixed with `distrobox enter rust-dev --`.

If it is editing files, Git, or VS Code actions → it runs on the **host** as usual.