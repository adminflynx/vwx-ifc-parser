//! `vwx`: command line tool to study `.vwx` files.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use vwx_binary::{diff, header::Header, hexdump::hexdump, record, scan, Container};
use vwx_model::ObjectType;

fn type_name(code: u8) -> String {
    match ObjectType::from_code(code as u16) {
        ObjectType::Unknown(_) if code == record::AUX_DATA_TYPE => "AuxData".into(),
        ObjectType::Unknown(_) => "?".into(),
        t => format!("{t:?}"),
    }
}

#[derive(Parser)]
#[command(
    name = "vwx",
    version,
    about = "Inspect and reverse engineer Vectorworks .vwx files"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// One-page summary: header, size, compressed streams, entropy profile.
    Info { file: PathBuf },
    /// Print the decoded header.
    Header { file: PathBuf },
    /// Hex dump of a byte range.
    Hex {
        file: PathBuf,
        #[arg(long, default_value_t = 0, value_parser = parse_num)]
        offset: usize,
        #[arg(long, default_value_t = 256, value_parser = parse_num)]
        len: usize,
    },
    /// List printable strings (ASCII and UTF-16).
    Strings {
        file: PathBuf,
        #[arg(long, default_value_t = 4)]
        min_len: usize,
    },
    /// Find embedded zlib/gzip streams; optionally write them inflated to a folder.
    Streams {
        file: PathBuf,
        #[arg(long)]
        extract: Option<PathBuf>,
    },
    /// Entropy per block (high = compressed/encrypted, low = tables/text).
    Entropy {
        file: PathBuf,
        #[arg(long, default_value_t = 4096, value_parser = parse_num)]
        block: usize,
    },
    /// Search for a text (ASCII and UTF-16LE) or a number stored as f64.
    Find {
        file: PathBuf,
        #[arg(long, conflicts_with = "number")]
        text: Option<String>,
        #[arg(long)]
        number: Option<f64>,
        #[arg(long, default_value_t = 1e-6)]
        epsilon: f64,
    },
    /// Write the decoded (decompressed) body to a file.
    Body { file: PathBuf, out: PathBuf },
    /// List the object records of the body.
    Records {
        file: PathBuf,
        /// Only records of this object type.
        #[arg(long = "type")]
        type_code: Option<u8>,
        /// Print UTF-16 strings found in each record.
        #[arg(long)]
        strings: bool,
    },
    /// Document summary decoded so far (layers, classes, record formats, objects).
    Summary {
        file: PathBuf,
        /// Print the full document model as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Print the document name table (classes, record formats, styles...).
    Names { file: PathBuf },
    /// Count records per object type.
    Types { file: PathBuf },
    /// Compare two files byte by byte.
    Diff {
        a: PathBuf,
        b: PathBuf,
        #[arg(long, default_value_t = 8)]
        merge_gap: usize,
        /// Bytes of context to hex dump around each change.
        #[arg(long, default_value_t = 64)]
        context: usize,
    },
}

fn parse_num(s: &str) -> Result<usize, String> {
    let r = match s.strip_prefix("0x") {
        Some(h) => usize::from_str_radix(h, 16),
        None => s.parse(),
    };
    r.map_err(|e| e.to_string())
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).with_context(|| format!("reading {}", path.display()))
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Info { file } => {
            let bytes = read(&file)?;
            println!("file: {} ({} bytes)", file.display(), bytes.len());
            match Header::parse(&bytes) {
                Ok(h) => println!(
                    "header: \"{}\", saved by {}.{}.{} ({}), build {}, format revision {:#x}, internal version {:#x}",
                    h.version_text,
                    h.app_version.0,
                    h.app_version.1,
                    h.app_version.2,
                    h.app_year().map(|y| y.to_string()).unwrap_or_default(),
                    h.build,
                    h.format_revision,
                    h.internal_version
                ),
                Err(e) => println!("header: {e}"),
            }
            let streams = scan::compressed_streams(&bytes);
            println!("compressed streams: {}", streams.len());
            for s in streams.iter().take(20) {
                println!(
                    "  {:#010x} {:?} {} -> {} bytes",
                    s.offset, s.kind, s.compressed_len, s.decompressed_len
                );
            }
            let map = scan::entropy_map(&bytes, 4096);
            let high = map.iter().filter(|(_, e)| *e > 7.5).count();
            println!(
                "entropy: {high}/{} blocks of 4 KiB above 7.5 bits/byte",
                map.len()
            );
            let strings = scan::strings(&bytes, 6);
            println!("strings (>= 6 chars): {}", strings.len());
            for s in strings.iter().take(30) {
                println!("  {:#010x} {:?} {}", s.offset, s.encoding, s.text);
            }
        }
        Command::Header { file } => {
            let h = Header::parse(&read(&file)?)?;
            println!("{h:#?}");
        }
        Command::Hex { file, offset, len } => {
            let bytes = read(&file)?;
            let end = (offset + len).min(bytes.len());
            print!("{}", hexdump(&bytes[offset.min(end)..end], offset));
        }
        Command::Strings { file, min_len } => {
            for s in scan::strings(&read(&file)?, min_len) {
                println!("{:#010x}\t{:?}\t{}", s.offset, s.encoding, s.text);
            }
        }
        Command::Streams { file, extract } => {
            let streams = scan::compressed_streams(&read(&file)?);
            if let Some(dir) = &extract {
                std::fs::create_dir_all(dir)?;
            }
            for s in &streams {
                println!(
                    "{:#010x}\t{:?}\t{}\t{}",
                    s.offset, s.kind, s.compressed_len, s.decompressed_len
                );
                if let (Some(dir), false) = (&extract, s.data.is_empty()) {
                    std::fs::write(dir.join(format!("stream_{:08x}.bin", s.offset)), &s.data)?;
                }
            }
        }
        Command::Entropy { file, block } => {
            for (off, e) in scan::entropy_map(&read(&file)?, block) {
                let bar = "#".repeat((e * 5.0).round() as usize);
                println!("{off:#010x} {e:5.2} {bar}");
            }
        }
        Command::Find {
            file,
            text,
            number,
            epsilon,
        } => {
            let bytes = read(&file)?;
            if let Some(t) = text {
                for o in scan::find_all(&bytes, t.as_bytes()) {
                    println!("{o:#010x}\tascii");
                }
                let utf16: Vec<u8> = t.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
                for o in scan::find_all(&bytes, &utf16) {
                    println!("{o:#010x}\tutf16le");
                }
            }
            if let Some(n) = number {
                for (o, le) in scan::find_f64(&bytes, n, epsilon) {
                    println!("{o:#010x}\tf64 {}", if le { "LE" } else { "BE" });
                }
            }
        }
        Command::Body { file, out } => {
            let c = Container::parse(&read(&file)?)?;
            std::fs::write(&out, &c.body)?;
            println!(
                "{:?} body at {:#x}: {} bytes -> {}",
                c.encoding,
                c.body_offset,
                c.body.len(),
                out.display()
            );
        }
        Command::Records {
            file,
            type_code,
            strings,
        } => {
            let c = Container::parse(&read(&file)?)?;
            let recs = record::records(&c.body);
            let (list, err) = match recs {
                Ok(r) => (r, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            for r in list
                .iter()
                .filter(|r| type_code.is_none_or(|t| t == r.type_code))
            {
                let tag = r
                    .fourcc()
                    .map(|f| String::from_utf8_lossy(&f).into_owned())
                    .unwrap_or_default();
                print!(
                    "{:#010x}\t{:#7x}\ttype {:3} {:<22}\tidx {:3}\tflags {:#04x}\t{tag}",
                    r.offset,
                    r.len,
                    r.type_code,
                    type_name(r.type_code),
                    r.index,
                    r.flags
                );
                if strings {
                    print!("\t{:?}", r.utf16_strings(3));
                }
                println!();
            }
            if let Some(e) = err {
                println!("error: {e}");
            }
        }
        Command::Summary { file, json } => {
            let c = Container::parse(&read(&file)?)?;
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
            let doc = vwx_binary::document::build(&c, name)?;
            if json {
                println!("{}", doc.to_json_pretty());
            } else {
                println!(
                    "Vectorworks {}",
                    doc.source.vectorworks_version.as_deref().unwrap_or("?")
                );
                println!("layers ({}):", doc.layers.len());
                for l in &doc.layers {
                    println!("  {}", l.name);
                }
                println!("classes ({}):", doc.classes.len());
                for c in &doc.classes {
                    println!("  {}", c.name);
                }
                println!("record formats ({}):", doc.record_formats.len());
                for r in &doc.record_formats {
                    println!("  {}", r.name);
                }
                let mut counts = std::collections::BTreeMap::new();
                for o in &doc.objects {
                    *counts
                        .entry(format!("{:?}", o.object_type()))
                        .or_insert(0usize) += 1;
                }
                println!("objects ({}):", doc.objects.len());
                for (t, n) in counts {
                    println!("  {t:<20} {n}");
                }
            }
        }
        Command::Names { file } => {
            let c = Container::parse(&read(&file)?)?;
            let recs = record::records(&c.body)?;
            for (i, n) in vwx_binary::NameTable::from_records(&recs).names {
                println!("{i:6}\t{n}");
            }
        }
        Command::Types { file } => {
            let c = Container::parse(&read(&file)?)?;
            let recs = record::records(&c.body)?;
            let mut counts = std::collections::BTreeMap::new();
            for r in &recs {
                *counts.entry(r.type_code).or_insert(0usize) += 1;
            }
            println!(
                "{} records ({:?} body, {} bytes)",
                recs.len(),
                c.encoding,
                c.body.len()
            );
            for (t, n) in counts {
                println!("{t:4} {:<24} {n}", type_name(t));
            }
        }
        Command::Diff {
            a,
            b,
            merge_gap,
            context,
        } => {
            let (da, db) = (read(&a)?, read(&b)?);
            let d = diff::diff(&da, &db, merge_gap);
            println!(
                "A: {} bytes, B: {} bytes, common prefix {} bytes, common suffix {} bytes",
                d.len_a, d.len_b, d.common_prefix, d.common_suffix
            );
            println!(
                "changed A: {:#x}+{}  changed B: {:#x}+{}",
                d.changed_a.offset, d.changed_a.len, d.changed_b.offset, d.changed_b.len
            );
            if d.same_size_regions.is_empty() {
                let show = |name: &str, bytes: &[u8], r: &diff::Region| {
                    let start = r.offset.saturating_sub(16);
                    let end = (r.offset + r.len.min(context)).min(bytes.len());
                    println!("--- {name}");
                    print!("{}", hexdump(&bytes[start..end], start));
                };
                show("A", &da, &d.changed_a);
                show("B", &db, &d.changed_b);
            } else {
                println!(
                    "{} changed regions (same size files):",
                    d.same_size_regions.len()
                );
                for r in &d.same_size_regions {
                    println!("  {:#010x}+{}", r.offset, r.len);
                    let end = (r.offset + r.len).min(da.len());
                    print!(
                        "  A {}",
                        hexdump(&da[r.offset..end.min(r.offset + context)], r.offset)
                    );
                    print!(
                        "  B {}",
                        hexdump(&db[r.offset..end.min(r.offset + context)], r.offset)
                    );
                }
            }
        }
    }
    Ok(())
}
