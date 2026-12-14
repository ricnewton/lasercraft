//! Pure bounded self-contained project codec, distinct from public JSON exchange.
use crate::{
    model::{Document, DocumentError, MAX_FILE_BYTES},
    raster::{self, RasterError},
    text::{FontRegistry, SavedOutlines},
};
use std::{
    collections::{HashMap, HashSet},
    io::{Cursor, Read, Seek, SeekFrom, Write},
};
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter, write::SimpleFileOptions};
pub const MAX_PROJECT_BYTES: usize = 1024 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ProjectError {
    #[error("Invalid project archive")]
    Invalid,
    #[error("Project resource limit reached")]
    ResourceLimit,
    #[error(transparent)]
    Raster(#[from] RasterError),
    #[error("{}", match .0 {
        DocumentError::Invalid(_) => "Invalid project document".into(),
        error => error.to_string(),
    })]
    Document(DocumentError),
}
impl crate::ErrorCode for ProjectError {
    fn code(&self) -> &'static str {
        match self {
            Self::Invalid => "invalid_project",
            Self::ResourceLimit => "project_resource_limit",
            Self::Raster(e) => e.code(),
            Self::Document(DocumentError::Invalid(_)) => "invalid_document",
            Self::Document(e) => e.code(),
        }
    }
}
struct BoundedWriter(Cursor<Vec<u8>>);
impl Write for BoundedWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self
            .0
            .position()
            .checked_add(b.len() as u64)
            .is_none_or(|n| n > MAX_PROJECT_BYTES as u64)
        {
            return Err(std::io::Error::other("Project output limit"));
        }
        self.0.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl Seek for BoundedWriter {
    fn seek(&mut self, p: SeekFrom) -> std::io::Result<u64> {
        let old = self.0.position();
        let n = self.0.seek(p)?;
        if n > MAX_PROJECT_BYTES as u64 {
            self.0.set_position(old);
            return Err(std::io::Error::other("Project seek limit"));
        }
        Ok(n)
    }
}
pub fn encode_project(document: &Document) -> Result<Vec<u8>, ProjectError> {
    let metadata = document.metadata_json().map_err(ProjectError::Document)?;
    let assets = raster::assets(document)?;
    let outlines = document.saved_outlines();
    if assets.is_empty() && outlines.is_empty() {
        return Ok(metadata);
    }
    encode_container("document.json", &metadata, &assets, &outlines)
}
/// The container entry holding each text's saved outline.
const OUTLINES: &str = "text-outlines.json";
const MAX_OUTLINES_BYTES: usize = 16 * 1024 * 1024;
/// The metadata, the outlines and every raster asset.
const MAX_ENTRIES: usize = raster::MAX_ASSETS + 2;
pub fn encode_container(
    name: &str,
    metadata: &[u8],
    assets: &HashMap<String, std::sync::Arc<raster::RasterAsset>>,
    outlines: &SavedOutlines,
) -> Result<Vec<u8>, ProjectError> {
    if metadata.len() > MAX_FILE_BYTES {
        return Err(ProjectError::ResourceLimit);
    }
    let mut writer = ZipWriter::new(BoundedWriter(Cursor::new(Vec::new())));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .last_modified_time(DateTime::default());
    writer
        .start_file(name, options)
        .map_err(|_| ProjectError::ResourceLimit)?;
    writer
        .write_all(metadata)
        .map_err(|_| ProjectError::ResourceLimit)?;
    if !outlines.is_empty() {
        let bytes = serde_json::to_vec(outlines).map_err(|_| ProjectError::Invalid)?;
        if bytes.len() > MAX_OUTLINES_BYTES {
            return Err(ProjectError::ResourceLimit);
        }
        writer
            .start_file(OUTLINES, options)
            .map_err(|_| ProjectError::ResourceLimit)?;
        writer
            .write_all(&bytes)
            .map_err(|_| ProjectError::ResourceLimit)?;
    }
    let mut names = assets.keys().collect::<Vec<_>>();
    names.sort();
    for hash in names {
        writer
            .start_file(format!("assets/{hash}.png"), options)
            .map_err(|_| ProjectError::ResourceLimit)?;
        writer
            .write_all(assets[hash].png_bytes())
            .map_err(|_| ProjectError::ResourceLimit)?;
    }
    Ok(writer
        .finish()
        .map_err(|_| ProjectError::ResourceLimit)?
        .0
        .into_inner())
}
fn read_entry(
    entry: &mut zip::read::ZipFile<'_, Cursor<&[u8]>>,
    cap: usize,
) -> Result<Vec<u8>, ProjectError> {
    if entry.size() > cap as u64 {
        return Err(ProjectError::ResourceLimit);
    }
    let mut bytes = Vec::new();
    entry
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ProjectError::Invalid)?;
    if bytes.len() > cap {
        return Err(ProjectError::ResourceLimit);
    }
    if bytes.len() as u64 != entry.size() {
        return Err(ProjectError::Invalid);
    }
    Ok(bytes)
}
pub fn decode_project(bytes: &[u8], fonts: &FontRegistry) -> Result<Document, ProjectError> {
    if bytes.len() > MAX_PROJECT_BYTES {
        return Err(ProjectError::ResourceLimit);
    }
    if !bytes.starts_with(b"PK") {
        return Document::from_json_with_fonts(bytes, fonts).map_err(ProjectError::Document);
    }
    let (metadata, assets, outlines) = decode_container(bytes, "document.json")?;
    let doc = Document::from_metadata_with_assets(&metadata, fonts, &assets, &outlines)
        .map_err(ProjectError::Document)?;
    let used = raster::assets(&doc)?;
    if used.len() != assets.len() || used.keys().any(|h| !assets.contains_key(h)) {
        return Err(ProjectError::Invalid);
    }
    Ok(doc)
}

pub type ContainerAssets = HashMap<String, std::sync::Arc<raster::RasterAsset>>;
pub fn decode_container(
    bytes: &[u8],
    metadata_name: &str,
) -> Result<(Vec<u8>, ContainerAssets, SavedOutlines), ProjectError> {
    if bytes.len() > MAX_PROJECT_BYTES {
        return Err(ProjectError::ResourceLimit);
    }
    preflight_zip(bytes, metadata_name)?;
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| ProjectError::Invalid)?;
    if zip.is_empty() || zip.len() > MAX_ENTRIES {
        return Err(ProjectError::ResourceLimit);
    }
    let mut metadata = None;
    let mut outlines = SavedOutlines::new();
    let mut assets = HashMap::new();
    let mut names = HashSet::new();
    let mut total = 0usize;
    let mut decoded_total = 0usize;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|_| ProjectError::Invalid)?;
        let name = entry
            .name()
            .map_err(|_| ProjectError::Invalid)?
            .into_owned();
        if !names.insert(name.clone())
            || entry.is_dir()
            || entry.encrypted()
            || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000)
        {
            return Err(ProjectError::Invalid);
        }
        if name == metadata_name {
            metadata = Some(read_entry(&mut entry, MAX_FILE_BYTES)?);
        } else if name == OUTLINES {
            outlines = serde_json::from_slice(&read_entry(&mut entry, MAX_OUTLINES_BYTES)?)
                .map_err(|_| ProjectError::Invalid)?;
        } else {
            let hash = name
                .strip_prefix("assets/")
                .and_then(|n| n.strip_suffix(".png"))
                .filter(|h| {
                    h.len() == 64
                        && h.bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                })
                .ok_or(ProjectError::Invalid)?;
            total = total
                .checked_add(
                    usize::try_from(entry.size()).map_err(|_| ProjectError::ResourceLimit)?,
                )
                .ok_or(ProjectError::ResourceLimit)?;
            if total > raster::MAX_DOCUMENT_ENCODED {
                return Err(ProjectError::ResourceLimit);
            }
            let png = read_entry(&mut entry, raster::MAX_ENCODED_BYTES)?;
            if raster::sha256(&png) != hash {
                return Err(ProjectError::Raster(RasterError::AssetMismatch));
            }
            let (w, h) = raster::inspect_png(&png)?;
            decoded_total = decoded_total
                .checked_add(w as usize * h as usize * 4)
                .ok_or(ProjectError::ResourceLimit)?;
            if decoded_total > raster::MAX_DOCUMENT_RGBA {
                return Err(ProjectError::ResourceLimit);
            }
            let asset = raster::decode_png(&png)?;
            assets.insert(hash.to_owned(), asset);
        }
    }
    Ok((metadata.ok_or(ProjectError::Invalid)?, assets, outlines))
}

/// ZIP32 directory admission before zip's filename-index allocation/deduplication.
/// This codec excludes ZIP64, multidisk, prepended data and archive comments.
fn preflight_zip(bytes: &[u8], metadata_name: &str) -> Result<(), ProjectError> {
    fn u16_at(b: &[u8], p: usize) -> Result<u16, ProjectError> {
        Ok(u16::from_le_bytes(
            b.get(p..p + 2)
                .ok_or(ProjectError::Invalid)?
                .try_into()
                .unwrap(),
        ))
    }
    fn u32_at(b: &[u8], p: usize) -> Result<u32, ProjectError> {
        Ok(u32::from_le_bytes(
            b.get(p..p + 4)
                .ok_or(ProjectError::Invalid)?
                .try_into()
                .unwrap(),
        ))
    }
    let e = bytes.len().checked_sub(22).ok_or(ProjectError::Invalid)?;
    if bytes.get(e..e + 4) != Some(b"PK\x05\x06")
        || u16_at(bytes, e + 4)? != 0
        || u16_at(bytes, e + 6)? != 0
        || u16_at(bytes, e + 20)? != 0
    {
        return Err(ProjectError::Invalid);
    }
    let count = usize::from(u16_at(bytes, e + 10)?);
    if count == 0 || count > MAX_ENTRIES {
        return Err(ProjectError::ResourceLimit);
    }
    if usize::from(u16_at(bytes, e + 8)?) != count {
        return Err(ProjectError::Invalid);
    }
    let size = u32_at(bytes, e + 12)? as usize;
    let start = u32_at(bytes, e + 16)? as usize;
    if start.checked_add(size) != Some(e) || bytes.get(..4) != Some(b"PK\x03\x04") {
        return Err(ProjectError::Invalid);
    }
    let mut p = start;
    let mut names = HashSet::new();
    let mut offsets = HashSet::new();
    let mut ranges = Vec::new();
    let mut total = 0usize;
    for _ in 0..count {
        let header = bytes
            .get(p..p.checked_add(46).ok_or(ProjectError::Invalid)?)
            .ok_or(ProjectError::Invalid)?;
        if header[..4] != *b"PK\x01\x02" {
            return Err(ProjectError::Invalid);
        }
        let n = usize::from(u16_at(header, 28)?);
        let extra = usize::from(u16_at(header, 30)?);
        let comment = usize::from(u16_at(header, 32)?);
        let flags = u16_at(header, 8)?;
        let method = u16_at(header, 10)?;
        if extra != 0
            || comment != 0
            || u16_at(header, 6)? > 20
            || !matches!(method, 0 | 8)
            || flags & !0x0808 != 0
            || u16_at(header, 34)? != 0
        {
            return Err(ProjectError::Invalid);
        }
        let end = p
            .checked_add(46)
            .and_then(|v| v.checked_add(n))
            .and_then(|v| v.checked_add(extra))
            .and_then(|v| v.checked_add(comment))
            .filter(|v| *v <= e)
            .ok_or(ProjectError::Invalid)?;
        let name = bytes.get(p + 46..p + 46 + n).ok_or(ProjectError::Invalid)?;
        if !names.insert(name) {
            return Err(ProjectError::Invalid);
        }
        let name = std::str::from_utf8(name).map_err(|_| ProjectError::Invalid)?;
        let cap = if name == metadata_name {
            MAX_FILE_BYTES
        } else if name == OUTLINES {
            MAX_OUTLINES_BYTES
        } else {
            let hash = name
                .strip_prefix("assets/")
                .and_then(|s| s.strip_suffix(".png"))
                .filter(|h| {
                    h.len() == 64
                        && h.bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                })
                .ok_or(ProjectError::Invalid)?;
            let _ = hash;
            raster::MAX_ENCODED_BYTES
        };
        let unpacked = u32_at(header, 24)? as usize;
        let packed = u32_at(header, 20)? as usize;
        let offset = u32_at(header, 42)? as usize;
        if unpacked > cap || packed > MAX_PROJECT_BYTES {
            return Err(ProjectError::ResourceLimit);
        }
        if name != metadata_name && name != OUTLINES {
            total = total
                .checked_add(unpacked)
                .ok_or(ProjectError::ResourceLimit)?;
            if total > raster::MAX_DOCUMENT_ENCODED {
                return Err(ProjectError::ResourceLimit);
            }
        }
        let mut x = p + 46 + n;
        let extra_end = x + extra;
        while x < extra_end {
            let kind = u16_at(bytes, x)?;
            let len = usize::from(u16_at(bytes, x + 2)?);
            if kind == 1 {
                return Err(ProjectError::Invalid);
            }
            x = x
                .checked_add(4)
                .and_then(|v| v.checked_add(len))
                .filter(|v| *v <= extra_end)
                .ok_or(ProjectError::Invalid)?;
        }
        if !offsets.insert(offset) {
            return Err(ProjectError::Invalid);
        }
        let local = bytes
            .get(offset..offset.checked_add(30).ok_or(ProjectError::Invalid)?)
            .ok_or(ProjectError::Invalid)?;
        if local[..4] != *b"PK\x03\x04" {
            return Err(ProjectError::Invalid);
        }
        let local_name = usize::from(u16_at(local, 26)?);
        let local_extra = usize::from(u16_at(local, 28)?);
        if local_extra != 0 || u16_at(local, 4)? > 20 {
            return Err(ProjectError::Invalid);
        }
        let payload = offset
            .checked_add(30)
            .and_then(|v| v.checked_add(local_name))
            .and_then(|v| v.checked_add(local_extra))
            .ok_or(ProjectError::Invalid)?;
        if payload.checked_add(packed).is_none_or(|v| v > start)
            || bytes.get(offset + 30..offset + 30 + local_name) != Some(name.as_bytes())
            || u16_at(local, 6)? != u16_at(header, 8)?
            || u16_at(local, 8)? != u16_at(header, 10)?
        {
            return Err(ProjectError::Invalid);
        }
        ranges.push((offset, payload + packed));
        p = end;
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err(ProjectError::Invalid);
    }
    if p != e || !names.contains(metadata_name.as_bytes()) || !offsets.contains(&0) {
        return Err(ProjectError::Invalid);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_writer_checks_seek_and_write_before_allocation() {
        let mut w = BoundedWriter(Cursor::new(Vec::new()));
        assert!(
            w.seek(SeekFrom::Start(MAX_PROJECT_BYTES as u64 + 1))
                .is_err()
        );
        assert_eq!(w.0.position(), 0);
        w.seek(SeekFrom::Start(MAX_PROJECT_BYTES as u64 - 1))
            .unwrap();
        assert!(w.write_all(&[1, 2]).is_err());
        assert!(w.0.get_ref().is_empty());
    }
    #[test]
    fn a_full_asset_set_and_outlines_reopen() {
        let png = |v: u8| {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgba);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[v, 0, 0, 255]).unwrap();
            drop(writer);
            bytes
        };
        let assets: ContainerAssets = (0..raster::MAX_ASSETS as u8)
            .map(|v| {
                let bytes = png(v);
                (raster::sha256(&bytes), raster::decode_png(&bytes).unwrap())
            })
            .collect();
        let layout = FontRegistry::bundled()
            .shape(&crate::text::TextSpec::new(
                "A",
                FontRegistry::bundled().list()[0].clone(),
                36.,
            ))
            .unwrap();
        let outlines = SavedOutlines::from([("k".into(), layout.saved())]);
        let archive = encode_container("document.json", b"{}", &assets, &outlines).unwrap();
        let (metadata, decoded, saved) = decode_container(&archive, "document.json").unwrap();
        assert_eq!(
            (metadata.as_slice(), decoded.len(), saved),
            (&b"{}"[..], 64, outlines)
        );
    }
}
