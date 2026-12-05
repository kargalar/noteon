use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use serde::{Serialize, de::DeserializeOwned};
use snow::{Builder, TransportState, params::NoiseParams};

use crate::error::{Error, Result};

use super::{Key, invalid};

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"Noteon LAN Sync v1";
const MAGIC: &[u8; 8] = b"NOTEON01";
const MAX_DATA: usize = 60 * 1024;
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(12);

pub(super) struct Channel {
    stream: TcpStream,
    transport: TransportState,
    encrypted: Vec<u8>,
    plaintext: Vec<u8>,
}

fn noise(error: snow::Error) -> Error {
    invalid(format!(
        "Could not authenticate the Noteon connection: {error}"
    ))
}

fn configure(stream: &TcpStream) -> Result<()> {
    // Winsock can inherit nonblocking mode from the discovery listener.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.set_nodelay(true)?;
    Ok(())
}

fn read_frame(stream: &mut TcpStream, buffer: &mut [u8]) -> Result<usize> {
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    let length = u16::from_be_bytes(length) as usize;
    if length == 0 || length > buffer.len() {
        return Err(invalid("Invalid network frame size."));
    }
    stream.read_exact(&mut buffer[..length])?;
    Ok(length)
}

fn write_frame(stream: &mut TcpStream, frame: &[u8]) -> Result<()> {
    let length = u16::try_from(frame.len()).map_err(|_| invalid("Invalid network frame size."))?;
    let mut buffer = Vec::with_capacity(frame.len() + 2);
    buffer.extend_from_slice(&length.to_be_bytes());
    buffer.extend_from_slice(frame);
    stream.write_all(&buffer)?;
    Ok(())
}

impl Channel {
    pub(super) fn finish_sending(&self) -> Result<()> {
        self.stream.shutdown(Shutdown::Write)?;
        Ok(())
    }

    pub(super) fn wait_for_peer_close(&mut self) {
        let _ = self.stream.read(&mut [0]);
    }

    pub(super) fn wait_for_message(&self, timeout: Duration) -> Result<bool> {
        self.stream.set_read_timeout(Some(timeout))?;
        let result = self.stream.peek(&mut [0]);
        self.stream.set_read_timeout(Some(TIMEOUT))?;
        match result {
            Ok(0) => Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }
    pub(super) fn set_read_timeout(&self, timeout: Option<Duration>) -> Result<()> {
        self.stream.set_read_timeout(timeout)?;
        Ok(())
    }

    pub(super) fn reset_read_timeout(&self) -> Result<()> {
        self.set_read_timeout(Some(TIMEOUT))
    }
    pub(super) fn connect(mut stream: TcpStream, id: &Key, secret: &[u8; 32]) -> Result<Self> {
        configure(&stream)?;
        let mut header = [0_u8; 40];
        header[..8].copy_from_slice(MAGIC);
        header[8..].copy_from_slice(id.as_str().as_bytes());
        stream.write_all(&header)?;
        Self::handshake(stream, &header, secret, true)
    }

    pub(super) fn accept<T>(
        mut stream: TcpStream,
        lookup: impl FnOnce(&Key) -> Result<([u8; 32], T)>,
    ) -> Result<(Self, T)> {
        configure(&stream)?;
        let mut header = [0_u8; 40];
        stream.read_exact(&mut header)?;
        if &header[..8] != MAGIC {
            return Err(invalid("Unsupported sync protocol."));
        }
        let id = std::str::from_utf8(&header[8..])
            .ok()
            .and_then(Key::parse)
            .ok_or_else(|| invalid("Invalid device identifier."))?;
        let (secret, data) = lookup(&id)?;
        Ok((Self::handshake(stream, &header, &secret, false)?, data))
    }

    fn handshake(
        mut stream: TcpStream,
        header: &[u8],
        secret: &[u8; 32],
        client: bool,
    ) -> Result<Self> {
        let params: NoiseParams = PATTERN.parse().map_err(noise)?;
        let mut prologue = PROLOGUE.to_vec();
        prologue.extend_from_slice(header);
        let builder = Builder::new(params).prologue(&prologue).psk(0, secret);
        let mut handshake = if client {
            builder.build_initiator()
        } else {
            builder.build_responder()
        }
        .map_err(noise)?;
        let mut frame = [0; 256];
        let mut output = [0; 256];
        for sending in [client, !client] {
            if sending {
                let length = handshake.write_message(&[], &mut frame).map_err(noise)?;
                write_frame(&mut stream, &frame[..length])?;
            } else {
                let length = read_frame(&mut stream, &mut frame)?;
                if handshake
                    .read_message(&frame[..length], &mut output)
                    .map_err(noise)?
                    != 0
                {
                    return Err(invalid("Unexpected handshake payload."));
                }
            }
        }
        Ok(Self {
            stream,
            transport: handshake.into_transport_mode().map_err(noise)?,
            encrypted: vec![0; MAX_DATA + 16],
            plaintext: vec![0; MAX_DATA],
        })
    }

    pub(super) fn send<T: Serialize>(&mut self, message: &T) -> Result<()> {
        let bytes = serde_json::to_vec(message).map_err(|error| invalid(error.to_string()))?;
        if bytes.len() > MAX_MESSAGE {
            return Err(invalid("This sync message exceeds the size limit."));
        }
        self.write_data(&(bytes.len() as u32).to_be_bytes())?;
        self.write_all(&bytes)?;
        Ok(())
    }

    pub(super) fn receive<T: DeserializeOwned>(&mut self) -> Result<T> {
        let mut header = [0; 4];
        self.read_data(&mut header)?;
        let length = u32::from_be_bytes(header) as usize;
        if length > MAX_MESSAGE {
            return Err(invalid("This sync message exceeds the size limit."));
        }
        let mut bytes = vec![0; length];
        self.read_exact(&mut bytes)?;
        serde_json::from_slice(&bytes)
            .map_err(|error| invalid(format!("Invalid sync message: {error}")))
    }

    fn write_data(&mut self, bytes: &[u8]) -> Result<()> {
        let length = self
            .transport
            .write_message(bytes, &mut self.encrypted)
            .map_err(noise)?;
        write_frame(&mut self.stream, &self.encrypted[..length])
    }

    fn read_data(&mut self, bytes: &mut [u8]) -> Result<()> {
        let length = read_frame(&mut self.stream, &mut self.encrypted)?;
        let count = self
            .transport
            .read_message(&self.encrypted[..length], &mut self.plaintext)
            .map_err(noise)?;
        if count != bytes.len() {
            return Err(invalid("Unexpected sync frame length."));
        }
        bytes.copy_from_slice(&self.plaintext[..count]);
        Ok(())
    }

    pub(super) fn send_file(&mut self, mut file: impl Read, length: u64) -> Result<()> {
        let mut buffer = vec![0_u8; MAX_DATA];
        let mut remaining = length;
        while remaining > 0 {
            let size = remaining.min(MAX_DATA as u64) as usize;
            file.read_exact(&mut buffer[..size])?;
            self.write_data(&buffer[..size])?;
            remaining -= size as u64;
        }
        Ok(())
    }

    pub(super) fn file_reader(&mut self, length: u64) -> FileReader<'_> {
        FileReader {
            channel: self,
            remaining: length,
            buffer: vec![0; MAX_DATA],
            start: 0,
            end: 0,
        }
    }
}

impl Write for Channel {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let size = bytes.len().min(MAX_DATA);
        self.write_data(&bytes[..size]).map_err(io::Error::other)?;
        Ok(size)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl Read for Channel {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let size = bytes.len().min(MAX_DATA);
        self.read_data(&mut bytes[..size])
            .map_err(io::Error::other)?;
        Ok(size)
    }
}

pub(super) struct FileReader<'a> {
    channel: &'a mut Channel,
    remaining: u64,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
}

impl Read for FileReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || output.is_empty() {
            return Ok(0);
        }
        if self.start == self.end {
            self.end = self.remaining.min(MAX_DATA as u64) as usize;
            self.channel
                .read_data(&mut self.buffer[..self.end])
                .map_err(io::Error::other)?;
            self.start = 0;
        }
        let count = output.len().min(self.end - self.start);
        output[..count].copy_from_slice(&self.buffer[self.start..self.start + count]);
        self.start += count;
        self.remaining -= count as u64;
        Ok(count)
    }
}
