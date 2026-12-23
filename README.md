# StructUA

Local Rust -> WebAssembly PDF/UA-1 (`ISO 14289-1`) structure compiler and visual remediation workbench.

Live workbench (0 bytes uploaded): **https://structua.pages.dev**

## Why this exists

Public universities, state/local agencies (US DOJ ADA Title II deadline: April 26, 2027), and European organizations (EAA) have thousands of existing PDFs from Word, LaTeX, PowerPoint, and InDesign that fail `veraPDF` and LMS accessibility scanners.

Existing tools force an uncomfortable trade-off:

- **Cloud web taggers (`PAVE`, `Equidox`, `PREP`)** require uploading documents to external servers (blocking FERPA, HIPAA, and unpublished government records), and `PAVE` halts on irregular tables with `RowSpan` / `ColSpan`.
- **Desktop suites (`Acrobat Pro`, `axesPDF`, `CommonLook`, `PDFix`)** cost $240-$1,000/year, often lock out macOS/Linux users, or pass internal checks while still failing `veraPDF` Clause 7.1 / Matterhorn Checkpoint 15.

`StructUA` compiles a pure-Rust PDF COS and content-stream rewriter (`structua-core`) to WebAssembly and native CLI. It leaves every rendered pixel unchanged (`300 DPI max_abs_pixel_diff == 0` under PDFium) while rewriting `BDC`/`EMC` marked-content trees, `StructTreeRoot` / `ParentTree` bindings, `RowSpan`/`ColSpan` table header graphs, `ToUnicode` / `CIDSet` metadata, and link `OBJR` records directly in local memory.

## Measured verification

Every build is tested offline against:

1. **Official `veraPDF 1.30.4` (`--flavour ua1`)**: `compliant == true` and `failedChecks == 0` across reviewed multi-page `.edu`, `.gov`, and IRS form PDFs, and `91.7%` zero-shot failure reduction (`81,505 -> 6,767`) across a 30-document / 396-page wild corpus before human alt-text input.
2. **PDFium 300-DPI pixel comparison**: `max_abs_pixel_diff == 0` (`RMSE = 0.0`) across all 396 corpus pages.
3. **Exact text extraction parity**: Page-by-page extracted character streams match the unmodified source PDFs.
4. **Network isolation**: `0` external bytes transmitted while opening, editing, or exporting PDFs.

## Free vs licensed scope

- **Free (no signup, no watermark)**: Full local inspection, visual editing, screen-reader transcript preview on any PDF, and full PDF/UA-1 export for documents up to **3 pages**.
- **Licensed (`$29` 14-day pass / `$15/mo` Solo / `$49/mo` Agency + CLI)**: Unlimited page counts and native `structua-cli` batch folder processing via offline Ed25519 license tokens.

## Public inspection source

Build instructions, supported diagnostics and local integrations: [Public inspection tools](docs/INSPECTOR.md).
