use deshcmd_viewer_host::{
    Catalog,
    native::{
        BlockKind, EMPHASIS, INLINE_CODE, NativeViewer, PreviewError, PreviewRequest,
        STRIKETHROUGH, STRONG, Snapshot, abi,
    },
};
use std::{env, fs, path::Path, process::Command};

const PLUGIN_ID: &str = "dev.deshhub.deshcmd.markdown";

fn build_plugin() -> tempfile::TempDir {
    let target = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "build",
            "--lib",
            "--locked",
            "--offline",
            "--target",
            deshcmd_viewer_host::TARGET,
            "--target-dir",
        ])
        .arg(target.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    target
}

fn with_viewer(test: impl FnOnce(&NativeViewer, &Path)) {
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join(PLUGIN_ID);
    fs::create_dir(&package).unwrap();
    let library = format!(
        "{}deshcmd_markdown{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    );
    fs::copy(
        build_plugin()
            .path()
            .join(deshcmd_viewer_host::TARGET)
            .join("debug")
            .join(&library),
        package.join(library),
    )
    .unwrap();
    fs::write(
        package.join("plugin.json"),
        include_bytes!("../plugin.json"),
    )
    .unwrap();
    let catalog = Catalog::scan(&[temp.path().into()]);
    let path = temp.path().join("Café.MARKDOWN");
    let registry = catalog.registry(|_| true);
    let package = registry
        .resolve(&path, None)
        .expect("discover Markdown package");
    assert_eq!(package.id, PLUGIN_ID);
    // SAFETY: The test loads only the library just built from this checkout.
    let viewer = unsafe { NativeViewer::load(package, &package.fingerprint) }.unwrap();
    test(&viewer, &path);
}

fn request(path: &Path) -> PreviewRequest<'_> {
    PreviewRequest {
        path,
        revision: 1,
        width: 800,
        height: 600,
        scale_milli: 1000,
        max_bytes: 512 * 1024,
        cancelled: &|| false,
    }
}

#[test]
fn renders_commonmark_with_presentation_links_and_images() {
    with_viewer(|viewer, path| {
        fs::write(path, "\u{feff}# Café\n\nA ***word***, `code` and ~~old~~. [Link](https://example.com/)\n\n3. First\n   - Nested\n4. Second\n\n```html\n  <p>literal</p>\n```\n\n<script>text</script>\n\n![Local chart](media/chart.png)\n").unwrap();
        let request = request(path);
        let rendered = viewer.prepare(&request).unwrap();
        assert_eq!(viewer.prefetch(&request).unwrap(), rendered);
        let Snapshot::StyledDocument { style, blocks } = rendered else {
            panic!("expected a styled document");
        };
        assert_eq!(style.background, Some([57, 57, 57]));
        assert_eq!(style.monospace, Some(true));
        assert_eq!(style.heading_percent, Some([120, 112, 106, 100, 100, 100]));
        assert_eq!(blocks[0].kind, BlockKind::Heading);
        assert_eq!(blocks[0].text, "# Café");
        assert_eq!(
            blocks[1].text,
            "A word, code and old. Link (https://example.com/)"
        );
        let styled = blocks[1]
            .runs
            .iter()
            .map(|run| {
                (
                    &blocks[1].text[run.start as usize..run.end as usize],
                    run.styles,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            styled,
            [
                ("word", STRONG | EMPHASIS),
                ("code", INLINE_CODE),
                ("old", STRIKETHROUGH),
                ("Link", abi::LINK),
                ("https://example.com/", abi::LINK_TARGET),
            ]
        );
        assert_eq!(blocks[2].kind, BlockKind::ListLine);
        assert_eq!(blocks[2].text, "3. First");
        assert_eq!(blocks[3].text, "    • Nested");
        assert_eq!(blocks[4].text, "4. Second");
        assert_eq!(blocks[5].kind, BlockKind::Code);
        assert_eq!(blocks[5].text, "  <p>literal</p>");
        assert_eq!(blocks[6].text.trim_end(), "<script>text</script>");
        assert_eq!(blocks[7].text, "Local chart");
        assert_eq!(blocks[7].kind, BlockKind::Image("media/chart.png".into()));

        fs::write(path, "").unwrap();
        let Snapshot::StyledDocument { blocks, .. } = viewer.prepare(&request).unwrap() else {
            panic!("expected an empty styled document");
        };
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].kind, BlockKind::Paragraph);
        assert!(blocks[0].text.is_empty());
    });
}

#[test]
fn limits_prediction_and_output_and_recovers_after_declining_files() {
    with_viewer(|viewer, path| {
        let request = request(path);
        fs::write(path, "x".repeat(512 * 1024 + 1)).unwrap();
        assert_eq!(viewer.prefetch(&request), Err(PreviewError::Skip));
        assert_eq!(viewer.prepare(&request), Err(PreviewError::Limit));
        fs::write(path, "x".repeat(64 * 1024 + 1)).unwrap();
        assert_eq!(viewer.prefetch(&request), Err(PreviewError::Skip));
        assert!(viewer.prepare(&request).is_ok());

        fs::write(path, b"invalid\0utf8\xff").unwrap();
        assert_eq!(viewer.prepare(&request), Err(PreviewError::Unsupported));
        fs::write(path, "*é*").unwrap();
        let budget = deshcmd_viewer_sdk::abi::DOCUMENT_BLOCK_BYTES + 2;
        assert_eq!(
            viewer.prepare(&PreviewRequest {
                max_bytes: budget,
                ..request
            }),
            Err(PreviewError::Limit)
        );
        let polls = std::cell::Cell::new(0);
        let cancel = || {
            polls.set(polls.get() + 1);
            polls.get() > 6
        };
        assert_eq!(
            viewer.prepare(&PreviewRequest {
                cancelled: &cancel,
                ..request
            }),
            Err(PreviewError::Cancelled)
        );
        assert!(viewer.prepare(&request).is_ok());
    });
}
