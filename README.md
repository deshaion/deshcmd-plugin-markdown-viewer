# DeshCmd Markdown viewer

The standalone viewer renders local UTF-8 `.md` and `.markdown` files in F3 Quick View. It uses CommonMark with strikethrough support and displays headings, paragraphs, ordered and unordered lists, code, and inline styles. HTML appears as literal text. Link destinations are selectable text that you can copy, and images contribute their alt text.

## Build and install

1. Download the ZIP for your platform from the GitHub release’s **Assets**.
2. In DeshCmd, open **Settings → Quick View → Plugins** and expand **Plugin folders**. Extract the ZIP into one of the listed roots so that `dev.deshhub.deshcmd.markdown` contains `plugin.json` and the native library.
3. Click **Rescan**, enable `dev.deshhub.deshcmd.markdown`, and save. Select [sample.md](sample.md) in a file pane and press **F3**.

To build from source, run `cargo build --release --locked` from this repository with Rust 1.95 or newer. Cargo fetches the viewer SDK from the pinned DeshCmd revision in `Cargo.toml`. Create a `dev.deshhub.deshcmd.markdown` directory in a plugin root and copy [plugin.json](plugin.json) and the library from `target/release/` into it. Use `libdeshcmd_markdown.so` on Linux, `libdeshcmd_markdown.dylib` on macOS, or `deshcmd_markdown.dll` on Windows. Add the matching entry to `libraries` if you build for another target.

Scroll in the preview and drag to select text across blocks. Press **Ctrl+C** (**⌘C** on macOS), or use **Copy to Clipboard** in the context menu. Disable the package in Settings and save to view the Markdown source. Quick View also falls back to its built-in preview if the plugin declines the file or exceeds the document budget.

Foreground rendering reads up to 512 KiB of source. Nearby prefetch skips files larger than 64 KiB. The host also limits document output to 512 KiB including block and style records. Older hosts that support `document.v1` still receive the semantic blocks and text.

To test the native package on the current target, run `cargo test --locked` from this repository.
