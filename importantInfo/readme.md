# Rust Development Setup on SteamOS

A beginner-friendly, **update-safe** Rust development environment on SteamOS, using
**Distrobox** for the toolchain and **VS Code** on the host for editing.

---

## Why this setup?

SteamOS has a **read-only, immutable filesystem**. Installing packages with `pacman`
directly on the host requires "developer mode," and those changes are **wiped on the
next SteamOS update**.

**Solution:** install the C toolchain and Rust inside a **Distrobox container**.
Distrobox is pre-installed on SteamOS 3.5+, and its container lives in your home
folder — so everything survives system updates.

| Component | Location | Survives updates? |
| :--- | :--- | :--- |
| SteamOS host | Read-only system | — |
| `rust-dev` container (Distrobox) | `~/.local/share/containers` | ✅ Yes |
| `cargo`, `rustc`, `gcc`, `cc` | Inside container | ✅ Yes |
| VS Code + `rust-analyzer` | Host (installed from official site) | ✅ Yes |
| Your Rust projects | `~/...` (shared home) | ✅ Yes |
| Git config (`~/.gitconfig`) | Shared home | ✅ Yes |

---

## One-time setup

### 1. Create the Distrobox container

```bash
distrobox create --name rust-dev --image archlinux:latest
```

### 2. Enter the container

```bash
distrobox enter rust-dev
```

> Your prompt changes (e.g. `user@rust-dev:~$`). **All installs below happen inside.**

### 3. Install the C toolchain (fixes "no default linker" warning)

```bash
sudo pacman -S --needed base-devel gcc
```

Verify:

```bash
cc --version
```

### 4. Install Rust via rustup

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Choose the **default option (1)** when prompted.

### 5. Load Rust into the current shell

```bash
source "$HOME/.cargo/env"
```

### 6. Verify

```bash
rustc --version
cargo --version
cc --version
```

### 7. (Recommended) Export tools to the host for `rust-analyzer`

Run **inside the container**:

```bash
distrobox-export --bin /home/deck/.cargo/bin/cargo --export-path /home/deck/.local/bin
distrobox-export --bin /home/deck/.cargo/bin/rustc --export-path /home/deck/.local/bin
distrobox-export --bin /home/deck/.cargo/bin/rust-analyzer --export-path /home/deck/.local/bin
```

> If `rust-analyzer` is missing, install it first:
> ```bash
> rustup component add rust-analyzer
> ```
> Then re-run the export.

**Restart VS Code** after exporting so it picks up the new PATH.

---

## Daily workflow

### Create a new project

```bash
cd ~/path/to/where/you/want/it
distrobox enter rust-dev -- cargo new my_project
```

### Create a release version
```bash
distrobox enter rust-dev -- cargo build --release
```

> ⚠️ `cargo new my_project` creates a **new subfolder** called `my_project/`.
> The `Cargo.toml` lives **inside** that subfolder.

### Open the project in VS Code

**File → Open Folder…** → select the **`my_project`** folder itself
(not its parent). A new VS Code terminal will then start inside the project.

### Build / run / test

From the project folder:

```bash
distrobox enter rust-dev -- cargo run
distrobox enter rust-dev -- cargo build
distrobox enter rust-dev -- cargo test
```

Or enter the container and work interactively:

```bash
distrobox enter rust-dev
cd ~/.../my_project
cargo run
```

---

## Key Distrobox commands (cheat sheet)

| Task | Command |
| :--- | :--- |
| Create container | `distrobox create --name rust-dev --image archlinux:latest` |
| Enter container (interactive shell) | `distrobox enter rust-dev` |
| Run a single command inside | `distrobox enter rust-dev -- <command>` |
| List containers | `distrobox list` |
| Stop a container | `distrobox stop rust-dev` |
| Remove a container | `distrobox rm rust-dev` |
| Export a binary to host | `distrobox-export --bin <path> --export-path ~/.local/bin` |
| Check version | `distrobox version` |

**Important:** The container's home directory is **shared with the host** (`/home/deck`).
Files in your home (projects, `~/.cargo`, `~/.gitconfig`) are visible from both sides.

---

## Common errors & fixes

| Error | Cause | Fix |
| :--- | :--- | :--- |
| `warn: no default linker (cc) was found` | Missing C toolchain | Install `base-devel gcc` **inside** the container |
| `could not find Cargo.toml in ...` | Running cargo from the parent folder | `cd` into the project folder first; or open the project folder itself in VS Code |
| `error: could not find Cargo.toml in /home/deck` | VS Code terminal opened in home | Open the project folder, not just any folder |
| `rust-analyzer` shows errors / no completions | Extension can't see container binaries | Run the export commands above, then restart VS Code |
| Git: "configure user.name and user.email" | Git identity not set | See Git section below |

---

## Git & GitHub

### One-time identity setup

```bash
git config --global user.name "SilentNorn"
git config --global user.email "dhomscheid+privategithub@gmail.com"
```

> Use `--global`, **not** `--gobal`. The quotes around the email are recommended.

Verify:

```bash
git config --get user.name
git config --get user.email
```

### Tips

- Commits are only attributed to your GitHub profile if the email matches an address
  added and verified under **GitHub → Settings → Emails**.
- To keep your email private in public repos, use GitHub's noreply address:
  ```bash
  git config --global user.email "SilentNorn@users.noreply.github.com"
  ```
- The Git config lives in `~/.gitconfig`, which is **shared** between host and
  container — configure once, use everywhere.

---

## Important gotchas

1. **Run installs inside the container** (`distrobox enter rust-dev`). Never install
   `base-devel` / `gcc` on the SteamOS host — it won't survive updates.
2. **`cargo new NAME` creates a subfolder.** `Cargo.toml` is in `NAME/`, not in the
   folder you ran the command from.
3. **Open the project folder in VS Code**, not a parent folder — the terminal then
   starts in the right place.
4. **Avoid spaces in project paths** if possible (e.g. `RustProjects` instead of
   `Rust projects`). If unavoidable, quote paths: `cd "/path/with space/project"`.
5. **Always call `cargo` via Distrobox** on the host:
   `distrobox enter rust-dev -- cargo <subcommand>`.
6. After exporting binaries, **restart VS Code** so `rust-analyzer` finds them.

---

## Environment summary

- **OS:** SteamOS (Arch-based, immutable)
- **Editor:** Visual Studio Code (installed directly from official site)
- **Rust toolchain:** `rustc`, `cargo`, `rust-analyzer` — inside `rust-dev` Distrobox container
- **C linker:** `gcc` / `cc` — inside `rust-dev` Distrobox container
- **AI assistant:** DeepSeek via "DeepSeek V4 for Copilot Chat" extension in VS Code
- **Git identity:** `SilentNorn` / `dhomscheid+privategithub@gmail.com` (global)