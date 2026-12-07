//! Pure, bounded PROTO-007 static file-transfer framing. No transport or device I/O.
use crate::{checksum::crc16_arc, job_archive::MAX_ARCHIVE_BYTES};
use std::fmt;

pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
pub const MAX_OFFSET: u64 = (1 << 40) - 1;
pub const MAX_WINDOW_SIZE: u32 = (1 << 24) - 1;
const PREFIX: usize = 10;
const DATA_HEADER: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileTransferError {
    InvalidPacketSize,
    InvalidChannel,
    WrongChannel,
    FrameTooLarge,
    TruncatedFrame,
    LengthMismatch,
    InvalidMagic,
    InvalidKind,
    HeaderChecksum,
    BodyChecksum,
    InvalidBody,
    OffsetOutOfRange,
    WindowOutOfRange,
    FileTooLarge,
    BeyondEof,
}
impl fmt::Display for FileTransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPacketSize => "Invalid file-transfer packet size",
            Self::InvalidChannel => "Invalid file-transfer channel",
            Self::WrongChannel => "Unexpected file-transfer channel",
            Self::FrameTooLarge => "File-transfer frame exceeds local cap",
            Self::TruncatedFrame => "Truncated file-transfer frame",
            Self::LengthMismatch => "File-transfer frame length mismatch",
            Self::InvalidMagic => "Invalid file-transfer magic",
            Self::InvalidKind => "Invalid file-transfer kind",
            Self::HeaderChecksum => "File-transfer header checksum mismatch",
            Self::BodyChecksum => "File-transfer body checksum mismatch",
            Self::InvalidBody => "Invalid file-transfer body",
            Self::OffsetOutOfRange => "File-transfer offset exceeds 40-bit range",
            Self::WindowOutOfRange => "File-transfer window exceeds 24-bit range",
            Self::FileTooLarge => "File-transfer file exceeds local archive cap",
            Self::BeyondEof => "File-transfer request starts beyond EOF",
        })
    }
}
impl std::error::Error for FileTransferError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketSize(usize);
impl PacketSize {
    pub fn new(bytes: usize) -> Result<Self, FileTransferError> {
        if !(1..=MAX_PAYLOAD_BYTES).contains(&bytes) {
            return Err(FileTransferError::InvalidPacketSize);
        }
        Ok(Self(bytes))
    }
    pub fn bytes(self) -> usize {
        self.0
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RangeRequest {
    pub channel: u8,
    pub offset: u64,
    pub window_size: u32,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DataPacket<'a> {
    pub channel: u8,
    pub offset: u64,
    pub data: &'a [u8],
}
impl fmt::Debug for DataPacket<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataPacket")
            .field("channel", &self.channel)
            .field("offset", &self.offset)
            .field("data_bytes", &self.data.len())
            .finish()
    }
}
fn channel(actual: u8, expected: u8) -> Result<(), FileTransferError> {
    if actual == 0 || expected == 0 {
        return Err(FileTransferError::InvalidChannel);
    }
    if actual != expected {
        return Err(FileTransferError::WrongChannel);
    }
    Ok(())
}
fn read_uint(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |n, b| (n << 8) | u64::from(*b))
}
fn body(frame: &[u8], cap: usize) -> Result<&[u8], FileTransferError> {
    if frame.len() > cap {
        return Err(FileTransferError::FrameTooLarge);
    }
    if frame.len() < PREFIX {
        return Err(FileTransferError::TruncatedFrame);
    }
    if frame[..2] != [0xBA, 0xBE] {
        return Err(FileTransferError::InvalidMagic);
    }
    if frame[5] & 0x7f != 33 {
        return Err(FileTransferError::InvalidKind);
    }
    let length = read_uint(&frame[2..5]) as usize;
    if frame.len() != PREFIX + length {
        return Err(FileTransferError::LengthMismatch);
    }
    if crc16_arc(&frame[..8]) != u16::from_be_bytes([frame[8], frame[9]]) {
        return Err(FileTransferError::HeaderChecksum);
    }
    let body = &frame[PREFIX..];
    if frame[5] & 0x80 == 0 && crc16_arc(body) != u16::from_be_bytes([frame[6], frame[7]]) {
        return Err(FileTransferError::BodyChecksum);
    }
    Ok(body)
}
pub fn decode_range_request(
    frame: &[u8],
    expected_channel: u8,
) -> Result<RangeRequest, FileTransferError> {
    let body = body(frame, 20)?;
    if body.len() != 10 || body[0] != 1 {
        return Err(FileTransferError::InvalidBody);
    }
    channel(body[1], expected_channel)?;
    Ok(RangeRequest {
        channel: body[1],
        offset: read_uint(&body[2..7]),
        window_size: read_uint(&body[7..10]) as u32,
    })
}
fn payload_range(offset: u64, len: usize) -> Result<(), FileTransferError> {
    if len == 0 {
        return Err(FileTransferError::InvalidBody);
    }
    if offset > MAX_OFFSET
        || offset
            .checked_add((len - 1) as u64)
            .is_none_or(|last| last > MAX_OFFSET)
    {
        return Err(FileTransferError::OffsetOutOfRange);
    }
    Ok(())
}
pub fn decode_data_frame(
    frame: &[u8],
    expected_channel: u8,
) -> Result<DataPacket<'_>, FileTransferError> {
    let body = body(frame, PREFIX + DATA_HEADER + MAX_PAYLOAD_BYTES)?;
    if body.len() <= DATA_HEADER || body[0] != 0x81 {
        return Err(FileTransferError::InvalidBody);
    }
    channel(body[1], expected_channel)?;
    let offset = read_uint(&body[2..7]);
    let data = &body[7..];
    payload_range(offset, data.len())?;
    Ok(DataPacket {
        channel: body[1],
        offset,
        data,
    })
}
pub fn encode_data_frame(
    channel_id: u8,
    offset: u64,
    data: &[u8],
    packet_size: PacketSize,
) -> Result<Vec<u8>, FileTransferError> {
    channel(channel_id, channel_id)?;
    if data.len() > packet_size.bytes() {
        return Err(FileTransferError::FrameTooLarge);
    }
    payload_range(offset, data.len())?;
    let len = DATA_HEADER + data.len();
    let mut frame = Vec::with_capacity(PREFIX + len);
    frame.extend_from_slice(&[0xBA, 0xBE]);
    frame.extend_from_slice(&(len as u32).to_be_bytes()[1..]);
    frame.extend_from_slice(&[0xA1, 0, 0]);
    frame.extend_from_slice(&crc16_arc(&frame).to_be_bytes());
    frame.extend_from_slice(&[0x81, channel_id]);
    frame.extend_from_slice(&offset.to_be_bytes()[3..]);
    frame.extend_from_slice(data);
    Ok(frame)
}
pub struct RangeChunks<'a> {
    file: &'a [u8],
    channel: u8,
    next: usize,
    end: usize,
    packet_size: PacketSize,
}
impl fmt::Debug for RangeChunks<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeChunks")
            .field("channel", &self.channel)
            .field("next", &self.next)
            .field("end", &self.end)
            .field("packet_size", &self.packet_size)
            .finish()
    }
}
impl<'a> Iterator for RangeChunks<'a> {
    type Item = DataPacket<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.next == self.end {
            return None;
        }
        let start = self.next;
        self.next += (self.end - self.next).min(self.packet_size.bytes());
        Some(DataPacket {
            channel: self.channel,
            offset: start as u64,
            data: &self.file[start..self.next],
        })
    }
}
pub fn range_chunks(
    file: &[u8],
    request: RangeRequest,
    packet_size: PacketSize,
) -> Result<RangeChunks<'_>, FileTransferError> {
    bounded_range_chunks(file, request, packet_size, MAX_ARCHIVE_BYTES)
}

/// Firmware has its own verified size boundary; this does not raise job limits.
pub fn firmware_range_chunks(
    image: &crate::firmware::VerifiedImage,
    request: RangeRequest,
    packet_size: PacketSize,
) -> Result<RangeChunks<'_>, FileTransferError> {
    bounded_range_chunks(
        image.bytes(),
        request,
        packet_size,
        crate::firmware::MAX_IMAGE_BYTES as usize,
    )
}

fn bounded_range_chunks(
    file: &[u8],
    request: RangeRequest,
    packet_size: PacketSize,
    limit: usize,
) -> Result<RangeChunks<'_>, FileTransferError> {
    channel(request.channel, request.channel)?;
    if file.len() > limit {
        return Err(FileTransferError::FileTooLarge);
    }
    if request.offset > MAX_OFFSET {
        return Err(FileTransferError::OffsetOutOfRange);
    }
    if request.window_size > MAX_WINDOW_SIZE {
        return Err(FileTransferError::WindowOutOfRange);
    }
    if request.offset > file.len() as u64 {
        return Err(FileTransferError::BeyondEof);
    }
    let next = request.offset as usize;
    let length = (file.len() - next).min(request.window_size as usize);
    let end = next
        .checked_add(length)
        .ok_or(FileTransferError::OffsetOutOfRange)?;
    Ok(RangeChunks {
        file,
        channel: request.channel,
        next,
        end,
        packet_size,
    })
}
