//! Package an already-built x86-64 executable on either host OS.
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Result, bail, ensure};
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};

const DOCS: [&str; 4] = [
    "README.md",
    "CHANGELOG.md",
    "assets/Inter-LICENSE.txt",
    "assets/Phosphor-LICENSE.txt",
];

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let Some(binary) = args.next() else {
        bail!("Usage: cargo run --example package -- <path to rustrinth or rustrinth.exe>");
    };
    let binary = Path::new(&binary);
    let bytes = fs::read(binary)?;
    let platform = if bytes.starts_with(b"\x7fELF\x02\x01") && bytes.get(18..20) == Some(&[62, 0]) {
        "linux"
    } else if bytes.starts_with(b"MZ") && bytes.len() >= 64 {
        let offset = u32::from_le_bytes(bytes[60..64].try_into()?) as usize;
        ensure!(
            bytes.get(offset..offset + 6) == Some(b"PE\0\0\x64\x86"),
            "Expected an AMD64 PE"
        );
        "windows"
    } else {
        bail!("Expected an x86-64 Linux or Windows binary");
    };
    let stem = format!("RustRinth-{}-{platform}-x86_64", env!("CARGO_PKG_VERSION"));
    let ext = if platform == "linux" { "tar.gz" } else { "zip" };
    let name = format!("{stem}.{ext}");
    fs::create_dir_all("dist")?;
    let path = Path::new("dist").join(&name);
    let mut files = vec![(
        if platform == "linux" {
            "rustrinth"
        } else {
            "rustrinth.exe"
        },
        bytes,
    )];
    for doc in DOCS {
        files.push((doc, fs::read(doc)?));
    }
    if platform == "linux" {
        let gz = GzEncoder::new(File::create(&path)?, Compression::default());
        let mut archive = tar::Builder::new(gz);
        for (file, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_mode(if file == "rustrinth" { 0o755 } else { 0o644 });
            header.set_size(data.len() as u64);
            header.set_cksum();
            archive.append_data(&mut header, format!("{stem}/{file}"), &data[..])?;
        }
        archive.into_inner()?.finish()?;
    } else {
        let mut zip = zip::ZipWriter::new(File::create(&path)?);
        for (file, data) in files {
            zip.start_file(
                format!("{stem}/{file}"),
                zip::write::SimpleFileOptions::default(),
            )?;
            zip.write_all(&data)?;
        }
        zip.finish()?;
    }
    let mut digest = Sha256::new();
    io::copy(&mut File::open(&path)?, &mut digest)?;
    let checksum = format!("{:x}  {name}\n", digest.finalize());
    fs::write(format!("dist/{name}.sha256"), &checksum)?;
    print!("{checksum}");
    Ok(())
}
