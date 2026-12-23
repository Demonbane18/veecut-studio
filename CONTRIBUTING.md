# Contributing to VeeCut Studio

Thank you for helping. Many useful contributions need no Rust at all.

What helps most is better editing rules (when to cut, when to zoom in, where captions go), new styles, test recordings with a clear licence, and bug reports with enough detail to repeat the problem. To report something, [open an issue](https://github.com/Demonbane18/veecut-studio/issues/new/choose) and pick a form. Security problems go through [SECURITY.md](SECURITY.md) instead.

## Good first contributions

- A style pack. `looks/gallery/` shows the files, and [skills.md](crates/veecut-engine/skill/reference/skills.md) explains the `veecut.toml` format. To start from an edit you already made, run `veecut skills new my-look --from-project -p SLUG`.
- A short recording for tests, with a clear licence such as CC0 or CC BY. Share a link in an issue. Video and sound files stay out of this repository.
- A Linux package. Today Linux users have to build from source. `scripts/package-macos.sh` and `.github/workflows/package-windows.yml` show what the other packages contain.
- A caption page that broke badly. Use the "Auto-edit made a poor draft" form and write down the words on that page.
- A page of the docs that confused you. Tell us where you got lost, or fix it.

## Set up from source

You need Rust 1.95 or newer, FFmpeg and ffprobe on your `PATH`, CMake and a C++ compiler.

```sh
# macOS
brew install ffmpeg cmake

# Ubuntu
sudo apt-get install ffmpeg cmake clang libclang-dev pkg-config libasound2-dev
```

On Windows, follow the [Windows section of the install guide](docs/install.md#windows). [ci.yml](.github/workflows/ci.yml) lists what our own test machines install.

Then get the code and open the editor. The last argument is a workspace folder, and the editor makes it if it does not exist.

```sh
git clone https://github.com/Demonbane18/veecut-studio
cd veecut-studio
cargo run -p veecut-studio --example studio -- /tmp/veecut-work
```

VeeCut keeps its settings, logs and speech models in `~/.veecut`. To keep your own settings out of a test, set `VEECUT_HOME` to an empty folder:

```sh
VEECUT_HOME="$(mktemp -d)" cargo run -p veecut-studio --example studio -- /tmp/veecut-work
```

In PowerShell, set `$env:VEECUT_HOME` first. An empty folder has no speech model, so the first transcription downloads one. The 28-second sample on the welcome screen works without it.

## Test your change

Run the tests of the module you changed. The word after `--` is the module name.

```sh
cargo test -p veecut-engine --lib -- captions
cargo test -p veecut-studio --lib -- timeline
cargo fmt --all
```

On every pull request, CI checks the formatting, runs the tests of the whole workspace on macOS, Ubuntu and Windows, and runs clippy. It also checks that the code still compiles with Rust 1.95 and that every dependency has a licence.

Changes reach `main` only through a pull request. Yours can merge once the `CI gate` check passes and every review conversation is resolved. When GitHub has no Mac free, it drops the Mac tests and the gate fails. CI then tries again by itself, up to three times.

## House rules

- Read [docs/architecture.md](docs/architecture.md) before you change code. If your change makes a part of it wrong, fix that part in the same pull request.
- Every change to a project goes through the Editor API, `ops::apply` or `ops::apply_all`. It checks the change before saving, and the user can undo it.
- Rust draws every picture. ffmpeg only decodes, encodes and filters audio.
- If you borrow an idea, a rule, a font or a sound, credit it in [CREDITS.md](CREDITS.md) with its licence.
- Keep commits small, with one subject each.
- Never commit API keys, private recordings or test videos.

## Code written with AI

Code written with AI is welcome if you have run it, you understand it, and you say so in the pull request. Expect questions about it in review, the same as for code you typed yourself.

## Licence

VeeCut Studio uses the [MIT licence](LICENSE), and your contribution will be under the same licence. Everyone who takes part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
