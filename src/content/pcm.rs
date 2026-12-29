//! RPD1 replaces RIFF in the 44-byte PCM header produced by export_sounds.
//! Before the pack's Zstd pass, split each channel's 16-bit sample deltas
//! into low and high byte planes. All other WAV files keep their RIFF header.
use super::invalid;
use std::io;

const MAGIC: &[u8; 4] = b"RPD1";
const HEADER: usize = 44;

fn channels(bytes: &[u8]) -> Option<usize> {
    let (head, data) = bytes.split_first_chunk::<HEADER>()?;
    let channels = u16::from_le_bytes([head[22], head[23]]);
    let valid = matches!(channels, 1 | 2)
        && head[4..8] == ((bytes.len() - 8) as u32).to_le_bytes()
        && &head[8..22] == b"WAVEfmt \x10\0\0\0\x01\0"
        && head[32..34] == (2 * channels).to_le_bytes()
        && &head[34..40] == b"\x10\0data"
        && head[40..44] == (data.len() as u32).to_le_bytes()
        && !data.is_empty()
        && data.len().is_multiple_of(2 * usize::from(channels));
    valid.then_some(usize::from(channels))
}

pub(super) fn applies(name: &str) -> bool {
    name.starts_with("sounds/") && name.ends_with(".wav")
}

pub(super) fn encode(wav: &[u8]) -> io::Result<Vec<u8>> {
    if !wav.starts_with(b"RIFF") {
        return Err(invalid("missing WAV header"));
    }
    let Some(channels) = channels(wav) else {
        return Ok(wav.to_vec());
    };
    let mut out = vec![0; wav.len()];
    out[..4].copy_from_slice(MAGIC);
    out[4..HEADER].copy_from_slice(&wav[4..HEADER]);
    let samples = wav[HEADER..].as_chunks::<2>().0;
    let frames = samples.len() / channels;
    for (ch, plane) in out[HEADER..].chunks_exact_mut(2 * frames).enumerate() {
        let (lo, hi) = plane.split_at_mut(frames);
        let mut previous = 0u16;
        for (i, &bytes) in samples.iter().skip(ch).step_by(channels).enumerate() {
            let sample = u16::from_le_bytes(bytes);
            [lo[i], hi[i]] = sample.wrapping_sub(previous).to_le_bytes();
            previous = sample;
        }
    }
    Ok(out)
}

pub(super) fn decode(bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    if !bytes.starts_with(MAGIC) {
        return Ok(bytes);
    }
    let channels = channels(&bytes).ok_or_else(|| invalid("invalid RPD1 sound"))?;
    let mut wav = vec![0; bytes.len()];
    wav[..4].copy_from_slice(b"RIFF");
    wav[4..HEADER].copy_from_slice(&bytes[4..HEADER]);
    let samples = wav[HEADER..].as_chunks_mut::<2>().0;
    let frames = samples.len() / channels;
    for (ch, plane) in bytes[HEADER..].chunks_exact(2 * frames).enumerate() {
        let (lo, hi) = plane.split_at(frames);
        let mut sample = 0u16;
        for (i, dst) in samples.iter_mut().skip(ch).step_by(channels).enumerate() {
            sample = sample.wrapping_add(u16::from_le_bytes([lo[i], hi[i]]));
            *dst = sample.to_le_bytes();
        }
    }
    Ok(wav)
}

#[test]
fn stereo_deltas_wrap_independently_and_reject_invalid_frames() -> io::Result<()> {
    let mut wav = b"RIFF0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\
                    \x40\x1f\0\0\0\x7d\0\0\x04\0\x10\0data\x0c\0\0\0"
        .to_vec();
    for sample in [1i16, -1, i16::MAX, i16::MIN, i16::MIN, i16::MAX] {
        wav.extend(sample.to_le_bytes());
    }
    let mut encoded = encode(&wav)?;
    assert!(encoded.starts_with(MAGIC));
    assert_eq!(decode(encoded.clone())?, wav);
    assert_eq!(decode(wav.clone())?, wav);
    assert!(decode(encoded[..encoded.len() - 1].to_vec()).is_err());
    encoded[22] = 0;
    assert!(decode(encoded).is_err());
    Ok(())
}
