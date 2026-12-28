//! The backup file, format 2: a header, then the payload encrypted in
//! 64 KiB chunks, so neither the vault nor its ciphertext is ever whole in
//! memory and nothing is base64-inflated.
//!
//! ```text
//! "POSMAVLT" | version u32 LE | header length u32 LE | header | chunk…
//! ```
//!
//! Chunks are AES-256-GCM in the STREAM construction (Hoang, Reyhanitabar,
//! Rogaway, Vizár): each nonce holds the chunk's number and a "last" flag,
//! so chunks cannot be reordered, dropped, repeated or cut off at the end.
//! Every chunk also authenticates everything before it in the file (magic,
//! version, header). Which chunk is last comes from the file's length, not
//! from the payload, so a file cut at a chunk boundary fails too.

use std::io::{self, Read, Write};

use aes_gcm::aead::stream::{DecryptorBE32, EncryptorBE32};
use aes_gcm::aead::Payload;
use aes_gcm::Aes256Gcm;
use zeroize::Zeroizing;

use crate::crypto::KEY_LEN;

const MAGIC: &[u8; 8] = b"POSMAVLT";
pub const VERSION: u32 = 2;
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
/// STREAM-BE32 takes 7 of the 12 nonce bytes; the rest are the counter and the flag.
pub const NONCE_PREFIX: usize = 7;
/// A header is a few hundred bytes; this only stops a wrong file from asking for gigabytes.
const MAX_HEADER: u32 = 64 * 1024;

fn broken() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "kopia jest uszkodzona albo niekompletna")
}

/// Writes the file's beginning, then encrypts whatever is written to it. `finish` ends the stream.
pub struct SealWriter<W: Write> {
    encryptor: Option<EncryptorBE32<Aes256Gcm>>,
    /// The file's beginning, authenticated by every chunk.
    start: Vec<u8>,
    buf: Zeroizing<Vec<u8>>,
    out: W,
}

impl<W: Write> SealWriter<W> {
    pub fn new(mut out: W, header: &[u8], key: &[u8; KEY_LEN], nonce: &[u8; NONCE_PREFIX]) -> io::Result<Self> {
        let len = u32::try_from(header.len()).ok().filter(|&n| n <= MAX_HEADER).ok_or_else(|| io::Error::other("za duży nagłówek kopii"))?;
        let mut start = MAGIC.to_vec();
        start.extend_from_slice(&VERSION.to_le_bytes());
        start.extend_from_slice(&len.to_le_bytes());
        start.extend_from_slice(header);
        out.write_all(&start)?;
        let encryptor = EncryptorBE32::<Aes256Gcm>::new(key.into(), nonce.into());
        Ok(SealWriter { encryptor: Some(encryptor), start, buf: Zeroizing::new(Vec::with_capacity(2 * CHUNK)), out })
    }

    fn seal(&mut self, chunk_len: usize, last: bool) -> io::Result<()> {
        let payload = Payload { msg: &self.buf[..chunk_len], aad: &self.start };
        let sealed = match (last, &mut self.encryptor) {
            (true, encryptor) => encryptor.take().ok_or_else(|| io::Error::other("kopia jest już zamknięta"))?.encrypt_last(payload),
            (false, Some(encryptor)) => encryptor.encrypt_next(payload),
            (false, None) => return Err(io::Error::other("kopia jest już zamknięta")),
        }
        .map_err(|_| io::Error::other("szyfrowanie kopii się nie udało"))?;
        self.out.write_all(&sealed)?;
        self.buf.drain(..chunk_len);
        Ok(())
    }

    /// Seals what is left as the last chunk (an empty one if nothing is) and hands back the output.
    pub fn finish(mut self) -> io::Result<W> {
        self.seal(self.buf.len(), true)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

impl<W: Write> Write for SealWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(data);
        // Strictly more than a chunk: a full one might still turn out to be the last.
        while self.buf.len() > CHUNK {
            self.seal(CHUNK, false)?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Reads the file's beginning: everything the chunks authenticate, and the header inside it.
pub fn read_start(input: &mut impl Read) -> Result<(Vec<u8>, Vec<u8>), String> {
    let not_ours = || "to nie jest kopia sejfu POSMA".to_string();
    let mut fixed = [0u8; 16];
    input.read_exact(&mut fixed).map_err(|_| not_ours())?;
    if &fixed[..8] != MAGIC {
        return Err(not_ours());
    }
    let version = u32::from_le_bytes(fixed[8..12].try_into().expect("4 bytes"));
    if version > VERSION {
        return Err("ta kopia pochodzi z nowszej wersji POSMA — zaktualizuj POSMA, żeby ją przywrócić".into());
    }
    let len = u32::from_le_bytes(fixed[12..16].try_into().expect("4 bytes"));
    if version < VERSION || len > MAX_HEADER {
        return Err(not_ours());
    }
    let mut header = vec![0u8; len as usize];
    input.read_exact(&mut header).map_err(|_| not_ours())?;
    let mut start = fixed.to_vec();
    start.extend_from_slice(&header);
    Ok((start, header))
}

/// Decrypts the chunks that follow the file's beginning. `remaining` is the
/// file's length after that beginning: it decides which chunk is the last.
pub struct OpenReader<R: Read> {
    decryptor: Option<DecryptorBE32<Aes256Gcm>>,
    start: Vec<u8>,
    input: R,
    remaining: u64,
    plain: Zeroizing<Vec<u8>>,
    pos: usize,
}

impl<R: Read> OpenReader<R> {
    pub fn new(input: R, start: Vec<u8>, key: &[u8; KEY_LEN], nonce: &[u8; NONCE_PREFIX], remaining: u64) -> Self {
        let decryptor = DecryptorBE32::<Aes256Gcm>::new(key.into(), nonce.into());
        OpenReader { decryptor: Some(decryptor), start, input, remaining, plain: Zeroizing::new(Vec::new()), pos: 0 }
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        let frame_len = self.remaining.min((CHUNK + TAG) as u64) as usize;
        if frame_len < TAG {
            return Err(broken());
        }
        let mut frame = vec![0u8; frame_len];
        self.input.read_exact(&mut frame).map_err(|_| broken())?;
        self.remaining -= frame_len as u64;
        let payload = Payload { msg: &frame, aad: &self.start };
        let plain = match (self.remaining == 0, &mut self.decryptor) {
            (true, decryptor) => decryptor.take().ok_or_else(broken)?.decrypt_last(payload),
            (false, Some(decryptor)) => decryptor.decrypt_next(payload),
            (false, None) => return Err(broken()),
        }
        .map_err(|_| broken())?;
        self.plain = Zeroizing::new(plain);
        self.pos = 0;
        Ok(())
    }
}

impl<R: Read> Read for OpenReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.plain.len() {
            if self.decryptor.is_none() {
                return Ok(0);
            }
            self.next_chunk()?;
        }
        let n = out.len().min(self.plain.len() - self.pos);
        out[..n].copy_from_slice(&self.plain[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; KEY_LEN] = [5; KEY_LEN];
    const NONCE: [u8; NONCE_PREFIX] = [9; NONCE_PREFIX];
    const HEADER: &[u8] = br#"{"h":1}"#;
    const BODY: usize = 16 + HEADER.len();

    fn seal(plain: &[u8]) -> Vec<u8> {
        let mut w = SealWriter::new(Vec::new(), HEADER, &KEY, &NONCE).unwrap();
        // Uneven writes, as a compressor makes them.
        for part in plain.chunks(7919) {
            w.write_all(part).unwrap();
        }
        w.finish().unwrap()
    }

    fn open(file: &[u8]) -> Result<Vec<u8>, String> {
        let mut input = file;
        let (start, _) = read_start(&mut input)?;
        let remaining = (file.len() - start.len()) as u64;
        let mut out = Vec::new();
        OpenReader::new(input, start, &KEY, &NONCE, remaining).read_to_end(&mut out).map_err(|e| e.to_string())?;
        Ok(out)
    }

    #[test]
    fn every_size_comes_back_whole() {
        for len in [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 3 * CHUNK + 5] {
            let plain: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
            let file = seal(&plain);
            assert_eq!(file.len(), BODY + len + len.div_ceil(CHUNK).max(1) * TAG, "no base64, one tag a chunk ({len} bytes)");
            assert_eq!(open(&file).unwrap(), plain, "{len} bytes");
            assert_eq!(read_start(&mut &file[..]).unwrap().1, HEADER);
        }
    }

    #[test]
    fn any_change_cut_or_swap_is_refused() {
        let plain: Vec<u8> = (0..3 * CHUNK + 100).map(|i| (i % 256) as u8).collect();
        let file = seal(&plain);
        let frame = CHUNK + TAG;

        let mut flipped = file.clone();
        flipped[BODY + frame + 10] ^= 1;
        assert!(open(&flipped).is_err(), "a changed byte");

        let mut header = file.clone();
        header[16] = b'['; // inside the header, which every chunk authenticates
        assert!(open(&header).is_err(), "a changed header");

        assert!(open(&file[..BODY + 2 * frame]).is_err(), "cut at a chunk boundary");
        assert!(open(&file[..file.len() - 1]).is_err(), "cut inside the last chunk");

        let mut swapped = file[..BODY].to_vec();
        swapped.extend_from_slice(&file[BODY + frame..BODY + 2 * frame]);
        swapped.extend_from_slice(&file[BODY..BODY + frame]);
        swapped.extend_from_slice(&file[BODY + 2 * frame..]);
        assert!(open(&swapped).is_err(), "two chunks swapped");

        let mut longer = file.clone();
        longer.extend_from_slice(&[0; TAG]);
        assert!(open(&longer).is_err(), "something appended");
    }

    #[test]
    fn a_wrong_or_newer_file_says_so_before_any_decryption() {
        assert_eq!(open(br#"{"format":"posma-vault-backup","version":1}"#).unwrap_err(), "to nie jest kopia sejfu POSMA");
        let mut newer = seal(b"x");
        newer[8] = 3;
        assert!(open(&newer).unwrap_err().contains("nowszej wersji"));
    }
}
