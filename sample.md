# Quick View Markdown

Use F3 to open or close this document. Drag to select across blocks and copy with the keyboard or context menu.

This paragraph includes **strong text**, *emphasis*, ~~strikethrough~~, and `inline code`.

1. Open the preview.
2. Scroll to the code example.
   - This nested item is deliberately long so it wraps in a narrow Quick View pane. Each continuation line should align with the first word of the item, and copying it should preserve the original text.
3. Copy the rendered text.

```rust
fn main() {
    println!("Hello, Markdown!");
}
```

Click [the README](README.md) to preview another local file. [CommonMark](https://commonmark.org/) appears with a copyable web address. The following HTML appears as written.

<div>Literal HTML</div>

## Block quotes and task lists

> Quick View keeps text selectable across headings, lists, and code.
>
> A quote can include a [link](https://commonmark.org/) and `inline code`.

- [x] Open the sample in Quick View.
- [ ] Try copying across multiple blocks.

---

### Preview elements

| Element | Example |
| --- | --- |
| Emphasis | **Strong** and *emphasized* text |
| Code | `println!()` |

### Local image

![Three colored bars on a dark background](sample-image.png)

You can select and copy text before and after the image.
