//! Apple IMG3 firmware container parser (ported from `IMG3Container.swift`).

use std::fmt;

const HEADER_SIZE: usize = 20;
const TAG_HEADER_SIZE: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Img3Error {
    NotImg3,
    Truncated,
    MissingDataTag,
}

impl Img3Error {
    pub fn user_message(&self) -> &'static str {
        "Brighton couldn't read this firmware component."
    }

    pub fn developer_detail(&self) -> &'static str {
        match self {
            Self::NotImg3 => "File does not start with the IMG3 magic (\"Img3\").",
            Self::Truncated => "File is shorter than a valid IMG3 container requires.",
            Self::MissingDataTag => "No DATA tag found while walking the IMG3 tag list.",
        }
    }
}

impl fmt::Display for Img3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.user_message(), self.developer_detail())
    }
}

impl std::error::Error for Img3Error {}

fn read_reversed_tag(data: &[u8], offset: usize, length: usize) -> String {
    let end = offset + length;
    let reversed: Vec<u8> = data[offset..end].iter().rev().copied().collect();
    String::from_utf8_lossy(&reversed).into_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Img3Container {
    pub identifier: String,
    pub is_encrypted: bool,
    /// The DATA tag's payload: `totalLength - 12`, not the tag's declared
    /// `dataLength` (which undercounts encrypted payloads).
    pub payload: Vec<u8>,
    /// The DATA tag's own declared length sub-field.
    pub declared_data_length: u32,
}

impl Img3Container {
    pub fn parse(data: &[u8]) -> Result<Self, Img3Error> {
        if data.len() < HEADER_SIZE {
            return Err(Img3Error::Truncated);
        }
        if read_reversed_tag(data, 0, 4) != "Img3" {
            return Err(Img3Error::NotImg3);
        }
        let identifier = read_reversed_tag(data, 16, 4);

        let mut offset = HEADER_SIZE;
        let mut encrypted = false;
        let mut data_payload: Option<Vec<u8>> = None;
        let mut declared_length: Option<u32> = None;

        while offset + TAG_HEADER_SIZE <= data.len() {
            let tag_magic = read_reversed_tag(data, offset, 4);
            let total_length = u32::from_le_bytes([
                data[offset + 4],
                data[offset + 5],
                data[offset + 6],
                data[offset + 7],
            ]) as usize;
            if total_length < TAG_HEADER_SIZE || total_length > data.len() - offset {
                break;
            }
            if tag_magic == "KBAG" {
                encrypted = true;
            } else if tag_magic == "DATA" {
                let payload_start = offset + TAG_HEADER_SIZE;
                let payload_length = total_length - TAG_HEADER_SIZE;
                data_payload = Some(data[payload_start..payload_start + payload_length].to_vec());
                declared_length = Some(u32::from_le_bytes([
                    data[offset + 8],
                    data[offset + 9],
                    data[offset + 10],
                    data[offset + 11],
                ]));
            }
            offset += total_length;
        }

        match (data_payload, declared_length) {
            (Some(payload), Some(declared_data_length)) => Ok(Self {
                identifier,
                is_encrypted: encrypted,
                payload,
                declared_data_length,
            }),
            _ => Err(Img3Error::MissingDataTag),
        }
    }
}
