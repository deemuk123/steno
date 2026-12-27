use clap::{Parser, Subcommand};
use std::collections::HashSet;
use std::io::{self, Read, Write};
use steno::build_codec;

mod assistant;

/// The name this program is installed under. Used in every message that tells
/// the user what to type.
const BIN: &str = env!("CARGO_BIN_NAME");

#[derive(Parser)]
#[command(
    name = env!("CARGO_BIN_NAME"),
    about = "Shorten repetitive text for LLMs, only when it saves tokens, and restore it exactly (experimental)",
    long_about = "Shorten repetitive text before it goes into an LLM, and restore it exactly.\n\n\
        `pack` gives text that repeats within one input a short alias and keeps the result \
        only if it has fewer tokens. `unpack` restores the original byte for byte. \
        `compress` and `decompress` are the older fixed phrase dictionary, which does not \
        save tokens. Experimental: see the README for measured results.",
    after_help = "Packs and statistics are kept in your config folder. Set STENO_CONFIG_DIR to use another folder.",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Shorten repetitive text with per-input aliases, if that saves tokens
    #[command(long_about = "Shorten repetitive text with per-input aliases.\n\n\
        Text that repeats within the input (path prefixes, repeated lines) gets a short \
        alias, and a legend at the top says what each alias stands for. The result is \
        kept only if it has fewer tokens than the input, counted with the o200k_base \
        tokenizer and with the legend included. Otherwise the input is written out \
        unchanged. `unpack` restores the original byte for byte.")]
    Pack {
        /// Input file (omit to read from stdin)
        file: Option<std::path::PathBuf>,
        /// Leave the checksum out of the header (saves a few tokens; damage to
        /// the packed text is then not detected on unpack)
        #[arg(long)]
        no_checksum: bool,
        /// Leave the one-sentence explanation for the reader out of the header
        #[arg(long)]
        no_note: bool,
        /// Print token counts and the aliases to stderr
        #[arg(long)]
        stats: bool,
    },
    /// Restore text written by `pack`
    Unpack {
        /// Input file (omit to read from stdin)
        file: Option<std::path::PathBuf>,
        /// Fail if the text does not begin with a steno header, instead of
        /// passing it through as it is
        #[arg(long)]
        strict: bool,
    },
    /// Set up a coding assistant to pack long tool output before the model reads it
    #[command(
        long_about = "Set up a coding assistant to pack long tool output before the model reads it.\n\n\
        Adds two hooks. After a shell command or a search, the output is packed if that \
        saves tokens. Before a tool runs, a call with an alias the model copied into a \
        command, a path, a search or a subagent's prompt is stopped once, and the model is told \
        what the alias stands for. What a tool is given is never rewritten, and the same call \
        sent again runs as it is. Text a tool writes into a file, and the input of tools steno \
        does not know, are not looked at.\n\n\
        Without --copilot the hooks go into Claude Code's settings file. Every other setting \
        in it is kept, and the first time a copy of the file as it was is kept next to it. With --copilot \
        they go into a hook file of their own for GitHub Copilot CLI."
    )]
    Init {
        /// Set up GitHub Copilot CLI instead of Claude Code
        #[arg(long)]
        copilot: bool,
        /// Set up this project only (.claude/settings.json in this folder, or with --copilot .github/hooks/steno.json at the top of the repository)
        #[arg(long)]
        project: bool,
        /// Show the file that would be written without writing it
        #[arg(long)]
        print: bool,
    },
    /// Remove the hooks that `init` added
    Uninstall {
        /// Remove the hooks for GitHub Copilot CLI instead of Claude Code
        #[arg(long)]
        copilot: bool,
        /// Remove them from this project instead of your user settings
        #[arg(long)]
        project: bool,
    },
    /// Check that the setup `init` made works
    Doctor {
        /// Check the setup for GitHub Copilot CLI instead of Claude Code
        #[arg(long)]
        copilot: bool,
        /// Look at this project's setup instead of your user settings
        #[arg(long)]
        project: bool,
    },
    /// Handle one hook event from stdin (called by the assistant, not by hand)
    Hook,
    /// Shorten text with the fixed phrase dictionary (older mode; does not save tokens)
    Compress {
        /// Input file (omit to read from stdin)
        file: Option<std::path::PathBuf>,
    },
    /// Restore text written by `compress`
    Decompress {
        /// Input file (omit to read from stdin)
        file: Option<std::path::PathBuf>,
    },
    /// Show what compressing would do, in bytes, without printing the result
    Stats {
        /// Input file (omit to read from stdin)
        file: Option<std::path::PathBuf>,
    },
    /// Manage dictionary packs
    Dict {
        #[command(subcommand)]
        action: DictCommands,
    },
    /// Show the running total of bytes saved or added by `compress`
    Gain,
    /// Analyze text and record phrase frequencies for dictionary suggestions
    Learn {
        /// Input file (omit to read from stdin)
        file: Option<std::path::PathBuf>,
    },
    /// Show frequently-used phrases not yet in any dictionary
    Suggest {
        /// Number of suggestions to show (default: 20)
        #[arg(long, default_value = "20")]
        top: usize,
        /// Minimum occurrences before a phrase is suggested (default: 3)
        #[arg(long, default_value = "3")]
        min: u64,
        /// Auto-add all suggestions to personal dictionary without prompting
        #[arg(long)]
        add: bool,
    },
    /// Start the MCP server on stdin/stdout
    Serve,
}

#[derive(Subcommand)]
enum DictCommands {
    /// List installed dictionary packs
    List,
    /// Install a dictionary pack from a file
    Add {
        /// Path to the .toml dictionary pack
        path: std::path::PathBuf,
    },
    /// Remove an installed dictionary pack by name
    Remove {
        /// Pack file name as shown by `dict list`, with or without `.toml`
        name: String,
    },
    /// Add a single entry to your personal dictionary
    PersonalAdd {
        /// The phrase to compress (e.g. "in order to")
        phrase: String,
        /// The short code to replace it with (e.g. "→")
        code: String,
    },
}

fn read_input(file: Option<std::path::PathBuf>) -> Result<String, String> {
    match file {
        Some(path) => {
            std::fs::read_to_string(&path).map_err(|e| format!("cannot read {:?}: {}", path, e))
        }
        None => {
            let mut buf = String::new();
            io::stdin()
                .read_to_string(&mut buf)
                .map_err(|e| format!("cannot read stdin: {}", e))?;
            Ok(buf)
        }
    }
}

/// Ends the program with a message. If nobody reads the message any more,
/// the exit code still says that something went wrong.
fn die(msg: impl std::fmt::Display) -> ! {
    let _ = writeln!(io::stderr(), "{}: {}", BIN, msg);
    std::process::exit(1);
}

/// A reader that stops early (`| head`) is not an error, so a closed pipe ends
/// the program quietly. Any other write failure is reported.
fn stop_on_write_error(e: io::Error) -> ! {
    if e.kind() == io::ErrorKind::BrokenPipe {
        std::process::exit(0);
    }
    die(format!("cannot write output: {}", e));
}

/// Write text to stdout exactly as given.
fn write_out(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()
}

fn out_line(args: std::fmt::Arguments) {
    let mut out = io::stdout().lock();
    if let Err(e) = out.write_fmt(args).and_then(|_| out.write_all(b"\n")) {
        stop_on_write_error(e);
    }
}

/// `println!` that does not panic when stdout is closed or full.
macro_rules! outln {
    ($($arg:tt)*) => { out_line(format_args!($($arg)*)) };
}

/// A pack name is a plain file name: it may not point outside the packs folder.
/// The same rule applies on every platform, so a pack that can be installed
/// on one can be installed and removed on all of them.
fn pack_file_name(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".toml").unwrap_or(name);
    let plain =
        !stem.is_empty() && stem != "." && stem != ".." && !stem.contains(['/', '\\', ':', '\0']);
    plain.then(|| format!("{}.toml", stem))
}

/// True if text without a steno header still has the look of packed text: a
/// header further down, or a legend line near the top.
fn looks_like_damaged_pack(text: &str) -> bool {
    text.lines().take(4).any(|line| {
        if line.contains(steno::pack::MAGIC) {
            return true;
        }
        let mut chars = line.chars();
        let marked = chars
            .next()
            .is_some_and(|c| steno::pack::MARKERS.contains(&c));
        let rest = chars.as_str();
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        marked && digits > 0 && rest[digits..].starts_with('=')
    })
}

/// One line that says what `pack` did, in tokens.
fn pack_summary(input: &str, packed: &steno::pack::Packed) -> String {
    use steno::pack::{Skipped, TokenCounter};
    let counter = steno::pack::O200k;
    let (before, after) = match packed.tokens {
        Some(tokens) => (tokens.before, tokens.after),
        None => (counter.count(input), counter.count(&packed.text)),
    };
    let name = counter.name();
    match packed.skipped {
        None => format!(
            "{name} tokens: {before} -> {after} ({:.1}% smaller), {} aliases",
            100.0 * (before - after) as f64 / before as f64,
            packed.aliases.len()
        ),
        Some(reason) => {
            let why = match reason {
                Skipped::TooSmall => "the text is too short for a legend to pay for itself",
                Skipped::TooLarge => "the text is larger than the size limit",
                Skipped::NoFreeMarker => "every marker character already occurs in the text",
                Skipped::NothingToAlias => "nothing repeats often enough",
                Skipped::NotSmallerEnough => {
                    "the packed form was not smaller by the required margin"
                }
                Skipped::SelfCheckFailed => {
                    "the packed form did not restore exactly, which is a bug in steno; please report it"
                }
                _ => "no reason given",
            };
            if packed.changed {
                format!("{name} tokens: {before} -> {after}; not packed ({why}), wrapped because the text itself begins with a steno header")
            } else {
                format!("{name} tokens: {before}; left unchanged ({why})")
            }
        }
    }
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Commands::Compress { file } => {
            let input = read_input(file).unwrap_or_else(|e| die(e));
            let codec = build_codec();
            match codec.compress(&input) {
                Ok(out) => {
                    let gain_path = steno::config::gain_path();
                    steno::config::ensure_dirs().ok();
                    let mut stats = steno::gain::GainStats::load(&gain_path);
                    let written = write_out(&out.text);
                    // Count the run unless the output could not be produced.
                    let failed =
                        matches!(&written, Err(e) if e.kind() != io::ErrorKind::BrokenPipe);
                    if !failed {
                        stats.record(out.original_len, out.compressed_len, &gain_path);
                    }
                    if let Err(e) = written {
                        stop_on_write_error(e);
                    }
                }
                Err(e) => die(e),
            }
        }

        Commands::Decompress { file } => {
            let input = read_input(file).unwrap_or_else(|e| die(e));
            let codec = build_codec();
            match codec.decompress(&input) {
                Ok(out) => write_out(&out).unwrap_or_else(|e| stop_on_write_error(e)),
                Err(e) => die(e),
            }
        }

        Commands::Pack {
            file,
            no_checksum,
            no_note,
            stats,
        } => {
            let input = read_input(file).unwrap_or_else(|e| die(e));
            let mut options = steno::pack::PackOptions::default();
            options.checksum = !no_checksum;
            options.note = !no_note;
            let packed = steno::pack::pack(&input, &options);
            write_out(&packed.text).unwrap_or_else(|e| stop_on_write_error(e));
            if stats {
                // The text is out; a reader of the statistics that has gone
                // away must not turn that into a failure.
                use std::io::Write;
                let mut err = std::io::stderr().lock();
                let _ = writeln!(err, "{}", pack_summary(&input, &packed));
                for alias in &packed.aliases {
                    let _ = writeln!(
                        err,
                        "  {:>2}  used {:>4}x  {}",
                        alias.number, alias.uses, alias.value
                    );
                }
            }
        }

        Commands::Hook => assistant::hook(),
        Commands::Init {
            copilot: true,
            project,
            print,
        } => assistant::init_copilot(project, print),
        Commands::Init { project, print, .. } => assistant::init(project, print),
        Commands::Uninstall {
            copilot: true,
            project,
        } => assistant::uninstall_copilot(project),
        Commands::Uninstall { project, .. } => assistant::uninstall(project),
        Commands::Doctor {
            copilot: true,
            project,
        } => assistant::doctor_copilot(project),
        Commands::Doctor { project, .. } => assistant::doctor(project),

        Commands::Unpack { file, strict } => {
            let input = read_input(file).unwrap_or_else(|e| die(e));
            let has_header = input
                .strip_prefix('\u{feff}')
                .unwrap_or(&input)
                .starts_with(steno::pack::MAGIC);
            if !has_header {
                if strict {
                    die("the text does not begin with a steno header, so there is nothing to restore");
                }
                if looks_like_damaged_pack(&input) {
                    eprintln!(
                        "{BIN}: warning: this looks like packed text whose header line is missing or damaged; it is passed through as it is"
                    );
                }
            }
            match steno::pack::unpack(&input) {
                Ok(out) => write_out(&out).unwrap_or_else(|e| stop_on_write_error(e)),
                Err(e) => die(e),
            }
        }

        Commands::Stats { file } => {
            let input = read_input(file).unwrap_or_else(|e| die(e));
            let codec = build_codec();
            match codec.compress(&input) {
                Ok(out) => {
                    outln!("Original:   {} bytes", out.original_len);
                    outln!("Compressed: {} bytes", out.compressed_len);
                    outln!("Saved:      {}", out.saved_text());
                    if out.compressed_len >= out.original_len {
                        outln!("Compressing this text does not make it smaller.");
                    }
                }
                Err(steno::codec::StenoError::AlreadyCompressed) => {
                    outln!("This text is already steno-compressed.");
                    outln!("Run `{} decompress` first to see original stats.", BIN);
                }
                Err(e) => die(e),
            }
        }

        Commands::Dict { action } => match action {
            DictCommands::List => {
                let dir = steno::config::dicts_dir();
                if !dir.exists() {
                    outln!("No packs installed. ({})", dir.display());
                    return;
                }
                let mut found = false;
                for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| die(e)).flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                        outln!("{}", path.file_name().unwrap().to_string_lossy());
                        found = true;
                    }
                }
                if !found {
                    outln!("No packs installed.");
                }
            }

            DictCommands::Add { path } => {
                steno::dictionary::load_file(&path).unwrap_or_else(|e| die(e));
                let dest_dir = steno::config::dicts_dir();
                steno::config::ensure_dirs().unwrap_or_else(|e| die(e));
                let source_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !source_name.ends_with(".toml") {
                    die("a pack file name must end in .toml");
                }
                let file_name = pack_file_name(source_name)
                    .unwrap_or_else(|| die(format!("not a pack name: {:?}", source_name)));
                let dest = dest_dir.join(&file_name);
                if dest.exists() {
                    die(format!(
                        "a pack named {} is already installed. To replace it, first run: {} dict remove {}",
                        file_name, BIN, file_name
                    ));
                }
                std::fs::copy(&path, &dest).unwrap_or_else(|e| die(e));
                outln!("Installed: {}", dest.display());
            }

            DictCommands::Remove { name } => {
                let dir = steno::config::dicts_dir();
                let file_name = pack_file_name(&name)
                    .unwrap_or_else(|| die(format!("not a pack name: {:?}", name)));
                let target = dir.join(file_name);
                if !target.is_file() {
                    die(format!(
                        "pack not found: {} (see `{} dict list`)",
                        name, BIN
                    ));
                }
                std::fs::remove_file(&target).unwrap_or_else(|e| die(e));
                outln!("Removed: {}", name);
            }

            DictCommands::PersonalAdd { phrase, code } => {
                let path = steno::config::personal_dict_path();
                steno::config::ensure_dirs().unwrap_or_else(|e| die(e));

                // Load existing personal.toml or create a default skeleton
                let mut table: toml::Table = if path.exists() {
                    let content = std::fs::read_to_string(&path)
                        .unwrap_or_else(|e| die(format!("cannot read personal.toml: {}", e)));
                    toml::from_str(&content)
                        .unwrap_or_else(|e| die(format!("invalid personal.toml: {}", e)))
                } else {
                    let mut meta = toml::Table::new();
                    meta.insert("name".into(), toml::Value::String("personal".into()));
                    meta.insert(
                        "description".into(),
                        toml::Value::String("Personal custom entries".into()),
                    );
                    meta.insert("author".into(), toml::Value::String("user".into()));
                    meta.insert("version".into(), toml::Value::String("1.0.0".into()));
                    meta.insert("language".into(), toml::Value::String("en".into()));
                    let mut t = toml::Table::new();
                    t.insert("meta".into(), toml::Value::Table(meta));
                    t.insert("entries".into(), toml::Value::Table(toml::Table::new()));
                    t
                };

                // Add entry to [entries] table
                let entries = table
                    .entry("entries")
                    .or_insert(toml::Value::Table(toml::Table::new()))
                    .as_table_mut()
                    .unwrap_or_else(|| die("malformed [entries] section in personal.toml"));
                entries.insert(phrase.clone(), toml::Value::String(code.clone()));

                // Write back
                let content = toml::to_string_pretty(&table)
                    .unwrap_or_else(|e| die(format!("cannot serialize personal.toml: {}", e)));
                std::fs::write(&path, content)
                    .unwrap_or_else(|e| die(format!("cannot write personal.toml: {}", e)));

                outln!("Added: {:?} → {:?}", phrase, code);
                outln!("Personal dict: {}", path.display());
            }
        },

        Commands::Gain => {
            let path = steno::config::gain_path();
            let stats = steno::gain::GainStats::load(&path);
            if stats.total_runs == 0 {
                outln!(
                    "No compression runs recorded yet. Run `{} compress` first.",
                    BIN
                );
            } else {
                outln!("Steno gain report (bytes, not tokens)");
                outln!("-------------------------------------");
                outln!("Runs:       {}", stats.total_runs);
                outln!("Original:   {} bytes", stats.total_original_bytes);
                outln!("Compressed: {} bytes", stats.total_compressed_bytes);
                if stats.total_original_bytes == 0 {
                    outln!("Saved:      {} bytes", stats.bytes_saved());
                } else {
                    outln!(
                        "Saved:      {} bytes ({:.1}%)",
                        stats.bytes_saved(),
                        stats.percent_saved()
                    );
                }
                if stats.bytes_saved() < 0 {
                    outln!("Overall, compressing has made your text larger.");
                }
            }
        }

        Commands::Learn { file } => {
            let input = read_input(file).unwrap_or_else(|e| die(e));
            let usage_path = steno::config::usage_path();
            steno::config::ensure_dirs().unwrap_or_else(|e| die(e));

            let mut stats = steno::learn::UsageStats::load(&usage_path);
            let before = stats.total_phrases();
            stats.learn_text(&input);
            let after = stats.total_phrases();
            stats.save(&usage_path);

            let new_phrases = after.saturating_sub(before);
            eprintln!("Learned from {} chars of text.", input.len());
            eprintln!("Tracked phrases: {} total (+{} new)", after, new_phrases);
            eprintln!(
                "Run `{} suggest` to see top candidates for your dictionary.",
                BIN
            );
        }

        Commands::Suggest { top, min, add } => {
            let usage_path = steno::config::usage_path();
            let stats = steno::learn::UsageStats::load(&usage_path);

            if stats.total_phrases() == 0 {
                outln!(
                    "No usage data yet. Run `{} learn <file>` on your common prompts first.",
                    BIN
                );
                return;
            }

            let codec = build_codec();
            // Build combined dict from codec for filtering
            let combined = {
                let mut d = codec.core_dict.clone();
                for (k, v) in &codec.domain_dict.entries {
                    d.entries.insert(k.clone(), v.clone());
                }
                d
            };

            // Collect all already-assigned codes so suggest_code() can dedup
            let mut existing_codes: HashSet<String> = combined.entries.values().cloned().collect();
            // Also include codes already in personal.toml
            let personal_path = steno::config::personal_dict_path();
            if personal_path.exists() {
                if let Ok(content) = std::fs::read_to_string(&personal_path) {
                    if let Ok(t) = toml::from_str::<toml::Table>(&content) {
                        if let Some(toml::Value::Table(entries)) = t.get("entries") {
                            for v in entries.values() {
                                if let toml::Value::String(code) = v {
                                    existing_codes.insert(code.clone());
                                }
                            }
                        }
                    }
                }
            }

            let suggestions = stats.suggestions(&combined, top, min);

            if suggestions.is_empty() {
                outln!("No phrases qualify yet (need {} occurrences minimum).", min);
                outln!("Run `{} learn` on more text, or lower --min.", BIN);
                return;
            }

            if add {
                // Auto-add all suggestions to personal.toml
                let personal_path = steno::config::personal_dict_path();
                let mut table: toml::Table = if personal_path.exists() {
                    let content = std::fs::read_to_string(&personal_path)
                        .unwrap_or_else(|e| die(format!("cannot read personal.toml: {}", e)));
                    toml::from_str(&content)
                        .unwrap_or_else(|e| die(format!("invalid personal.toml: {}", e)))
                } else {
                    let mut meta = toml::Table::new();
                    meta.insert("name".into(), toml::Value::String("personal".into()));
                    meta.insert(
                        "description".into(),
                        toml::Value::String("Personal custom entries".into()),
                    );
                    meta.insert("author".into(), toml::Value::String("user".into()));
                    meta.insert("version".into(), toml::Value::String("1.0.0".into()));
                    meta.insert("language".into(), toml::Value::String("en".into()));
                    let mut t = toml::Table::new();
                    t.insert("meta".into(), toml::Value::Table(meta));
                    t.insert("entries".into(), toml::Value::Table(toml::Table::new()));
                    t
                };

                let entries = table
                    .entry("entries")
                    .or_insert(toml::Value::Table(toml::Table::new()))
                    .as_table_mut()
                    .unwrap_or_else(|| die("malformed [entries] in personal.toml"));

                for (phrase, count) in &suggestions {
                    let base_code: String = phrase
                        .split_whitespace()
                        .filter_map(|w| w.chars().next())
                        .collect();
                    let code = steno::learn::suggest_code(phrase, &existing_codes);
                    existing_codes.insert(code.clone());
                    entries.insert(phrase.clone(), toml::Value::String(code.clone()));
                    if code != base_code {
                        outln!(
                            "Added: {:?} ({} uses) → {:?}  [renamed: {} → {}]",
                            phrase,
                            count,
                            code,
                            base_code,
                            code
                        );
                    } else {
                        outln!("Added: {:?} ({} uses) → {:?}", phrase, count, code);
                    }
                }

                let content = toml::to_string_pretty(&table)
                    .unwrap_or_else(|e| die(format!("cannot serialize personal.toml: {}", e)));
                std::fs::write(&personal_path, content)
                    .unwrap_or_else(|e| die(format!("cannot write personal.toml: {}", e)));
                outln!("\n{} entries added.", suggestions.len());
                outln!("Review and edit them in: {}", personal_path.display());
            } else {
                // Display-only mode
                outln!("{:<40} {:>6}  {:<12}", "Phrase", "Uses", "Proposed code");
                outln!("{}", "-".repeat(62));
                let mut display_codes = existing_codes.clone();
                for (phrase, count) in &suggestions {
                    let base_code: String = phrase
                        .split_whitespace()
                        .filter_map(|w| w.chars().next())
                        .collect();
                    let code = steno::learn::suggest_code(phrase, &display_codes);
                    display_codes.insert(code.clone());
                    if code != base_code {
                        outln!(
                            "{:<40} {:>6}  {:<12}  [renamed: {} → {}]",
                            phrase,
                            count,
                            code,
                            base_code,
                            code
                        );
                    } else {
                        outln!("{:<40} {:>6}  {:<12}", phrase, count, code);
                    }
                }
                outln!("\nTo add all: {} suggest --add", BIN);
                outln!("To add one: {} dict personal-add \"phrase\" \"code\"", BIN);
            }
        }

        Commands::Serve => {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(steno::mcp::server::run())
                .unwrap_or_else(|e| die(e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::pack_file_name;

    #[test]
    fn pack_names_stay_inside_the_packs_folder() {
        for bad in [
            "", ".", "..", ".toml", "../x", "a/b", "a\\b", "C:x", "..\\x", "/etc/x", "x\0y",
        ] {
            assert_eq!(pack_file_name(bad), None, "{:?} must be refused", bad);
        }
    }

    #[test]
    fn pack_names_work_with_or_without_the_extension() {
        assert_eq!(pack_file_name("x").as_deref(), Some("x.toml"));
        assert_eq!(pack_file_name("x.toml").as_deref(), Some("x.toml"));
        assert_eq!(pack_file_name("my.pack").as_deref(), Some("my.pack.toml"));
        assert_eq!(
            pack_file_name("steno-dict-code").as_deref(),
            Some("steno-dict-code.toml")
        );
    }
}
