//! Reads the Windows build from a WIM or ESD file (`sources\install.wim` or
//! `install.esd` on a Windows ISO) without DISM or admin rights.
//!
//! The file starts with a 208-byte header. At offset 72 it holds the
//! resource header of the XML metadata: 7 bytes of stored size, 1 byte of
//! flags, then the 8-byte offset and 8-byte original size. The XML is
//! UTF-16LE and stored uncompressed, also in ESD files, and lists every
//! image with its `<WINDOWS><VERSION><BUILD>`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const MAGIC: &[u8; 8] = b"MSWIM\0\0\0";
const HEADER_LEN: usize = 208;
/// Offset of the XML resource header in the WIM header.
const XML_RESHDR: usize = 72;
const RESHDR_LEN: usize = 24;
/// Resource header flag: the resource is compressed.
const RESHDR_COMPRESSED: u8 = 0x04;
/// The XML is a few KB per image; anything far bigger is not a real header.
const MAX_XML: u64 = 16 << 20;

/// `<ARCH>` of Windows for Intel and AMD PCs (PROCESSOR_ARCHITECTURE_AMD64);
/// 12 is ARM64, 0 is 32-bit.
pub const ARCH_AMD64: u32 = 9;

/// The Windows build of the images in a WIM or ESD file, e.g. 26300.
/// `None` if the file can't be read or isn't a WIM.
pub fn image_build(path: &Path) -> Option<u32> {
    build_from_xml(&read_xml(path)?)
}

/// The processor the first image is for (see [`ARCH_AMD64`]).
pub fn image_arch(path: &Path) -> Option<u32> {
    arch_from_xml(&read_xml(path)?)
}

fn arch_from_xml(xml: &str) -> Option<u32> {
    between(xml, "<ARCH>", "</ARCH>")?.trim().parse().ok()
}

fn read_xml(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut header = [0u8; HEADER_LEN];
    file.read_exact(&mut header).ok()?;
    let (offset, len) = xml_location(&header)?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut xml = vec![0u8; len];
    file.read_exact(&mut xml).ok()?;
    Some(decode(&xml))
}

/// UTF-16LE to text.
fn decode(bytes: &[u8]) -> String {
    let (pairs, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().map(|&p| u16::from_le_bytes(p)).collect();
    String::from_utf16_lossy(&units)
}

/// Offset and length of the XML metadata, from the WIM header.
fn xml_location(header: &[u8]) -> Option<(u64, usize)> {
    if header.get(..MAGIC.len())? != MAGIC {
        return None;
    }
    let reshdr = header.get(XML_RESHDR..XML_RESHDR + RESHDR_LEN)?;
    let size_and_flags = u64::from_le_bytes(reshdr[0..8].try_into().ok()?);
    let size = size_and_flags & 0x00FF_FFFF_FFFF_FFFF;
    let flags = reshdr[7];
    let offset = u64::from_le_bytes(reshdr[8..16].try_into().ok()?);
    if flags & RESHDR_COMPRESSED != 0 || size == 0 || size > MAX_XML {
        return None;
    }
    Some((offset, usize::try_from(size).ok()?))
}

/// The highest `<VERSION><BUILD>` in the WIM's XML. The images of
/// one ISO share a build, so the highest is that build.
fn build_from_xml(xml: &str) -> Option<u32> {
    let mut best = None;
    let mut rest = xml;
    while let Some(version) = between(rest, "<VERSION>", "</VERSION>") {
        if let Some(build) =
            between(version, "<BUILD>", "</BUILD>").and_then(|b| b.trim().parse::<u32>().ok())
        {
            best = best.max(Some(build));
        }
        let end = rest.find("</VERSION>")? + "</VERSION>".len();
        rest = &rest[end..];
    }
    best
}

/// The text between the first `open` and the `close` after it.
fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let len = text[start..].find(close)?;
    Some(&text[start..start + len])
}

/// An install.wim with nothing but its metadata, for one processor.
#[cfg(test)]
pub(crate) fn fake_for_arch(arch: u32) -> Vec<u8> {
    tests::fake_wim(
        &tests::utf16(&tests::XML.replace("<ARCH>9<", &format!("<ARCH>{arch}<"))),
        0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn utf16(text: &str) -> Vec<u8> {
        let mut out = vec![0xFF, 0xFE]; // BOM
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    /// A WIM header followed by its XML, the way Windows ISOs store it.
    pub(super) fn fake_wim(xml: &[u8], flags: u8) -> Vec<u8> {
        let mut wim = vec![0u8; HEADER_LEN];
        wim[..8].copy_from_slice(MAGIC);
        wim[8..12].copy_from_slice(&(HEADER_LEN as u32).to_le_bytes());
        wim[44..48].copy_from_slice(&2u32.to_le_bytes()); // image count
        let size = (xml.len() as u64) | (u64::from(flags) << 56);
        let r = XML_RESHDR;
        wim[r..r + 8].copy_from_slice(&size.to_le_bytes());
        wim[r + 8..r + 16].copy_from_slice(&(HEADER_LEN as u64).to_le_bytes());
        wim[r + 16..r + 24].copy_from_slice(&(xml.len() as u64).to_le_bytes());
        wim.extend_from_slice(xml);
        wim
    }

    pub(super) const XML: &str = "<WIM><TOTALBYTES>5368709120</TOTALBYTES>\
        <IMAGE INDEX=\"1\"><NAME>Windows 11 Home</NAME><WINDOWS><ARCH>9</ARCH>\
        <VERSION><MAJOR>10</MAJOR><MINOR>0</MINOR><BUILD>26300</BUILD>\
        <SPBUILD>9457</SPBUILD><SPLEVEL>0</SPLEVEL></VERSION></WINDOWS></IMAGE>\
        <IMAGE INDEX=\"2\"><NAME>Windows 11 Pro</NAME><WINDOWS><ARCH>9</ARCH>\
        <VERSION><MAJOR>10</MAJOR><MINOR>0</MINOR><BUILD>26300</BUILD>\
        <SPBUILD>9457</SPBUILD><SPLEVEL>0</SPLEVEL></VERSION></WINDOWS></IMAGE></WIM>";

    #[test]
    fn reads_the_build_from_a_wim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("install.wim");
        std::fs::write(&path, fake_wim(&utf16(XML), 0)).unwrap();
        assert_eq!(image_build(&path), Some(26300));
        assert_eq!(image_arch(&path), Some(ARCH_AMD64));
        std::fs::write(&path, fake_for_arch(12)).unwrap();
        assert_eq!(image_arch(&path), Some(12));
    }

    #[test]
    fn takes_the_highest_build() {
        let xml = "<WIM><IMAGE INDEX=\"1\"><VERSION><BUILD>22621</BUILD></VERSION></IMAGE>\
            <IMAGE INDEX=\"2\"><VERSION><BUILD> 26100 </BUILD></VERSION></IMAGE>\
            <IMAGE INDEX=\"3\"><VERSION><BUILD>x</BUILD></VERSION></IMAGE></WIM>";
        assert_eq!(build_from_xml(xml), Some(26100));
    }

    #[test]
    fn rejects_what_is_not_a_readable_wim() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("install.wim");

        let mut wrong_magic = fake_wim(&utf16(XML), 0);
        wrong_magic[0] = b'X';
        std::fs::write(&path, wrong_magic).unwrap();
        assert_eq!(image_build(&path), None, "wrong magic");

        std::fs::write(&path, fake_wim(&utf16(XML), RESHDR_COMPRESSED)).unwrap();
        assert_eq!(image_build(&path), None, "compressed XML");

        let mut truncated = fake_wim(&utf16(XML), 0);
        truncated.truncate(truncated.len() - 10);
        std::fs::write(&path, truncated).unwrap();
        assert_eq!(image_build(&path), None, "XML cut off");

        std::fs::write(&path, &fake_wim(&utf16(XML), 0)[..100]).unwrap();
        assert_eq!(image_build(&path), None, "header cut off");

        let no_build = "<WIM><IMAGE INDEX=\"1\"><NAME>x</NAME></IMAGE></WIM>";
        std::fs::write(&path, fake_wim(&utf16(no_build), 0)).unwrap();
        assert_eq!(image_build(&path), None, "no build in the XML");

        assert_eq!(image_build(&dir.path().join("missing.wim")), None);
    }
}
