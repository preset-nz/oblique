//! `oblique render <file> -o out.png` (Epic 29 story 8): opens a saved piece, applies `--set`s in
//! memory, cooks every layer through the sidecar, composites at full size on the GPU and writes a
//! PNG. The command line is rhizome's per-app harness (`rhizome_pom::cli`): its verbs (`read`,
//! `set`, `commands`, `descriptor`, `plugin build`, ...) come for free, and this adds `render`.
//!
//! The harness opens documents with Oblique's op catalogue, which only the sidecar knows
//! (`list_ops`): so a run that opens a document starts the sidecar first, and `--help` and a usage
//! error never do.
//!
//! Exit codes: the harness's 0 (done), 1 (the document can't be rendered as asked) and 2 (usage or
//! I/O), and 3 for "this machine can't render": no GPU adapter, or no sidecar.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;

use clap::{Parser, Subcommand};
use oblique_cook::sidecar::Launch;
use oblique_cook::{CookError, Cooker};
use oblique_model::{Catalogue, Oblique};
use oblique_render::{encode_png, render_tree, Failure, Level, RenderError, Renderer};
use rhizome_pom::cli::{parse_sets, run_with, Doc, Io};
use rhizome_pom::Pom;

/// The name people type: `--help` and the plugin bundle's `AGENTS.md` say `oblique render`, though
/// the dev binary is `oblique-cli` (`oblique` is the app's own).
const PROGRAM: &str = "oblique";

const SIDECAR_UNSET: &str =
    "no sidecar: set OBLIQUE_SIDECAR_DIR to the folder holding oblique-sidecar";

#[derive(Subcommand)]
enum Verb {
    /// Render the document's page at full size to a PNG; --set changes it in memory only
    ///
    /// Opens FILE, applies each --set to the copy in memory (the file is never written), cooks
    /// every layer through the sidecar and writes the page at document size as an 8-bit PNG.
    ///
    /// Find a path with `oblique read FILE`: every node's row, a modifier as
    /// /layers/<layer id>/<modifier id> with its op type. Then, for example:
    ///
    ///   oblique render piece.oblique -o frame.png \
    ///     --set /layers/<id>/<modifier>/params.progress=0.4
    ///
    /// Exit codes:
    ///   0  written
    ///   1  the document can't be rendered as asked: a refused --set, a missing picture,
    ///      an unsupported layer
    ///   2  usage or I/O: bad flags, a malformed --set, a file that won't open, -o not a
    ///      PNG, a failed write
    ///   3  this machine can't render: no GPU adapter, no sidecar
    #[command(verbatim_doc_comment)]
    Render {
        #[command(flatten)]
        doc: Doc,
        /// The PNG to write (replaced if it exists)
        #[arg(short, long)]
        output: PathBuf,
    },
}

/// The same verbs as a program of their own, only to read the command line before the harness
/// starts the sidecar: a malformed `--set` or an output that isn't a PNG is exit 2 at once.
#[derive(Parser)]
struct Probe {
    #[command(subcommand)]
    verb: Verb,
}

/// What the context closure leaves for the handler: one sidecar per run.
#[derive(Default)]
struct Setup {
    cooker: Option<Cooker>,
    /// The sidecar didn't start. The harness calls that exit 2 (the context failed); it is 3 here.
    sidecar_failed: bool,
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    if let Ok(Probe {
        verb: Verb::Render { doc, output },
    }) = Probe::try_parse_from(&args)
    {
        if let Err(why) = check_request(&doc, &output) {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    }
    let setup = Rc::new(RefCell::new(Setup::default()));
    let code = run_with::<Oblique, Verb>(
        PROGRAM,
        args,
        &mut std::io::stdin().lock(),
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
        {
            let setup = Rc::clone(&setup);
            move || match start_sidecar() {
                Ok(cooker) => {
                    // the harness opens documents with this catalogue: modifiers load as what
                    // the sidecar says they are, and `--set` is checked against their schema
                    let catalogue = Catalogue(cooker.catalogue().0.clone());
                    setup.borrow_mut().cooker = Some(cooker);
                    Ok(catalogue)
                }
                Err(why) => {
                    setup.borrow_mut().sidecar_failed = true;
                    Err(why)
                }
            }
        },
        {
            let setup = Rc::clone(&setup);
            move |pom, verb, io| match verb {
                Verb::Render { doc, output } => {
                    let cooker = setup.borrow_mut().cooker.take().expect("the context ran");
                    render(pom, cooker, &doc, &output, io)
                }
            }
        },
    );
    let failed = setup.borrow().sidecar_failed;
    ExitCode::from(if failed && code == 2 { 3 } else { code })
}

/// The checks that need no sidecar, no document and no GPU, so they come first.
fn check_request(doc: &Doc, output: &Path) -> Result<(), String> {
    parse_sets(&doc.sets)?;
    let is_png = output
        .extension()
        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("png"));
    if !is_png {
        return Err(format!("-o {}: only PNG for now", output.display()));
    }
    let folder = output.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(folder) = folder.filter(|f| !f.is_dir()) {
        return Err(format!(
            "-o {}: the folder {} doesn't exist",
            output.display(),
            folder.display()
        ));
    }
    Ok(())
}

/// Starts the sidecar and asks for its ops, or says why not.
fn start_sidecar() -> Result<Cooker, String> {
    let launch = Launch::locate().ok_or(SIDECAR_UNSET)?;
    Cooker::start(&launch).map_err(|e| match e {
        // already says what was run; one that exited or timed out before `list_ops` gets the same
        e @ CookError::Start { .. } => e.to_string(),
        e => format!("the sidecar didn't start ({}): {e}", launch.describe()),
    })
}

fn render(
    pom: &Pom<Oblique>,
    mut cooker: Cooker,
    doc: &Doc,
    output: &Path,
    io: &mut Io,
) -> Result<(), u8> {
    check_request(doc, output).map_err(|why| say(io, 2, &why))?;
    // the harness's own open: warnings, every --set as one values.set, the file never written
    io.open(pom, doc)?;
    // after the open, so a refused --set is reported on a machine with no GPU, and before a cook
    // that might take minutes
    let mut renderer = Renderer::new().map_err(|e| say(io, 3, &e.to_string()))?;
    // pictures and bakes resolve beside the document as the webview resolves them, from an absolute
    // path: a relative `piece.oblique` would resolve them against the root
    let project = std::path::absolute(&doc.file)
        .map_err(|e| say(io, 2, &format!("{}: {e}", doc.file.display())))?;
    let image = pom
        .read(|d| render_tree(&mut cooker, &mut renderer, d.tree(), &project, Level::Baked))
        .map_err(|e| {
            let machine = matches!(
                e,
                Failure::Render(RenderError::NoAdapter(_) | RenderError::Device(_))
            );
            say(io, if machine { 3 } else { 1 }, &e.to_string())
        })?;
    write_png(output, &encode_png(&image)).map_err(|why| say(io, 2, &why))?;
    let _ = writeln!(
        io.stdout,
        "wrote {} ({} \u{d7} {})",
        output.display(),
        image.width,
        image.height
    );
    Ok(())
}

/// Written beside `output` and renamed over it, so a failed or interrupted render never leaves a
/// partial PNG.
fn write_png(output: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut tmp = output.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    let outcome = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, output));
    if let Err(e) = outcome {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("{}: {e}", output.display()));
    }
    Ok(())
}

/// Says why and returns the exit code.
fn say(io: &mut Io, code: u8, message: &str) -> u8 {
    let _ = writeln!(io.stderr, "{message}");
    code
}
