# DeshCmd Markdown viewer

The standalone viewer renders local UTF-8 `.md` and `.markdown` files in F3 Quick View. It uses CommonMark with strikethrough, task lists, and tables. Quick View displays paragraphs, six heading levels marked with `#` through `######`, nested lists, quotes, dividers, and inline and fenced code. HTML appears as literal text. Link labels and destinations are selectable. With the updated DeshCmd host, local raster images appear within the document, with alt text shown below the image when supplied.

## Build and install

The plugin requires macOS 12.0 (Monterey) or newer on both Intel and Apple Silicon.

1. Download the ZIP for your platform from the GitHub release’s **Assets**.
2. In DeshCmd, open **Settings → Quick View → Plugins** and expand **Plugin folders**. Extract the ZIP into one of the listed roots so that `dev.deshhub.deshcmd.markdown` contains `plugin.json` and the native library.
3. Click **Rescan**, enable `dev.deshhub.deshcmd.markdown`, and save. Select [sample.md](sample.md) in a file pane and press **F3**.

To build from source, run `cargo build --release --locked` from this repository with Rust 1.95 or newer. Cargo fetches the viewer SDK from the pinned DeshCmd revision in `Cargo.toml`. Create a `dev.deshhub.deshcmd.markdown` directory in a plugin root and copy [plugin.json](plugin.json) and the library from `target/release/` into it. Use `libdeshcmd_markdown.so` on Linux, `libdeshcmd_markdown.dylib` on macOS, or `deshcmd_markdown.dll` on Windows. Add the matching entry to `libraries` if you build for another target.

Scroll in the preview and drag to select text across blocks. Press **Ctrl+C** (**⌘C** on macOS), or use **Copy to Clipboard** in the context menu. Disable the package in Settings and save to view the Markdown source. Quick View also falls back to its built-in preview if the plugin declines the file or exceeds the document budget.

With the updated DeshCmd host, the Markdown preview uses a charcoal reading surface, monospace text, compact headings, underlined link labels, and green code. Table columns use spaces to align cells in the monospace preview. The plugin supplies its colors, heading scales, margins, and spacing through the optional document presentation capability. It sends a versioned JSON record before the first block using the SDK’s document style API. The host validates these preferences and keeps the record out of selection and copying. Older hosts still receive selectable text and the original document block types.

Click a local link such as `[Notes](docs/notes.md)` to select the file in the source pane and update Quick View. With the text cursor on the link, press **Ctrl+Enter** (**⌘+Enter** on macOS). Local navigation uses the updated DeshCmd host and supports relative paths to files within the Markdown file's directory. Links within the current folder move the cursor and preserve file marks. If files are marked, a link into a subfolder opens a new tab to keep the marked listing available. Selecting another file cancels a pending link. Web URLs and heading anchors remain selectable text.

Reference an image by a path relative to the Markdown file, such as `![Diagram](images/diagram.png)`. Percent-encoded spaces are supported. Remote URLs, paths outside the document directory, missing files, and unsupported formats fall back to alt text. The viewer attempts up to eight images per document. A referenced file is limited to 32 MiB and the preview is scaled to fit the pane.

Foreground rendering reads up to 512 KiB of source. Nearby prefetch skips files larger than 64 KiB. The host also limits document output to 512 KiB including block and style records.

To test the native package on the current target, run `cargo test --locked` from this repository.
