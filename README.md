# StructUA

Local Rust -> WebAssembly PDF/UA-1 (`ISO 14289-1`) structure compiler and visual remediation workbench.

Live workbench (0 PDF bytes uploaded): **https://structua.pages.dev**

## Why this exists

Public universities, state/local agencies (US DOJ ADA Title II deadline: April 26, 2027), and European organizations (EAA) have thousands of existing PDFs from Word, LaTeX, Typst, Quarto, PowerPoint, and InDesign that fail `veraPDF` and LMS accessibility scanners even after basic auto-tagging.

Existing tools force an uncomfortable trade-off:

- **Cloud web taggers (`PAVE`, `Equidox`, `PREP`)** require uploading documents to external servers (blocking FERPA, HIPAA, and unpublished government records), and `PAVE` halts on irregular tables with `RowSpan` / `ColSpan`.
- **Desktop suites (`Acrobat Pro`, `axesPDF`, `CommonLook`, `PDFix`)** cost $240-$1,000/year, often lock out macOS/Linux users, or pass internal checks while still failing `veraPDF` Clause 7.1 / Matterhorn Checkpoint 15.

`StructUA` compiles a pure-Rust PDF COS and content-stream rewriter (`structua-core`) to WebAssembly and native CLI. It leaves every rendered pixel unchanged (`300 DPI max_abs_pixel_diff == 0` under PDFium) while rewriting `BDC`/`EMC` marked-content trees, `StructTreeRoot` / `ParentTree` bindings, irregular `RowSpan`/`ColSpan` table header graphs, `ToUnicode` / `CIDSet` metadata, and link `OBJR` records directly in local memory.

## Measured verification

Every build is tested offline against:

1. **Official `veraPDF 1.30.4` (`--flavour ua1`)**: `compliant == true` and `failedChecks == 0` across reviewed multi-page `.edu`, `.gov`, and IRS form PDFs, plus the bundled 15-page CC0 university syllabus (`1,058 -> 0` failed checks), and `91.7%` zero-shot failure reduction (`81,505 -> 6,767`) across a 30-document / 396-page wild corpus before human alt-text input.
2. **PDFium 300-DPI pixel comparison**: `max_abs_pixel_diff == 0` (`RMSE = 0.0`) across all 396 corpus pages.
3. **Exact text extraction parity**: Page-by-page extracted character streams match the unmodified source PDFs.
4. **Zero document upload**: `0` bytes of your PDF files, filenames, hashes, or diagnostic reports leave your device. Optional 1-character stage counts are disabled by default; online license verification and repair-engine delivery are handled separately from document processing.

## Free vs licensed scope

- **Free (`$0`, no signup)**: Full-document local inspection, visual irregular table & structure editing, and screen-reader transcript preview on any PDF (`0` PDF bytes uploaded).
- **Solo Pro (`$15/mo`)**: Single-PDF remediation export in the browser workbench and single-file `structua-cli`.
- **14-Day Sprint Pass (`$29` one-time, no automatic renewal)**: Single-PDF export, Browser Batch folder ZIP remediation, and single-file `structua-cli`.
- **Agency & CLI Batch (`$49/mo`)**: Single-PDF export, Browser Batch folder ZIP remediation, and native `structua-cli` batch folder processing.
- Card / Apple Pay / Google Pay orders via Paddle (14-day refund policy) and direct Base Mainnet USDC transfers are supported. Previously issued offline licenses retain their original terms.

## Public inspection source

Build instructions, supported diagnostics and local integrations: [Public inspection tools](docs/INSPECTOR.md).
