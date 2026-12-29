//! Keep the frame counts and sample rates used by Flash. The MP3 codec
//! adds a signed seek count before its payload. Opus music is stored as-is by rr-pack.
use crate::{Context, swf};
use anyhow::{Context as _, Result, ensure};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
};

fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-nostdin", "-v", "error", "-y"]);
    cmd
}

fn clip(body: &[u8]) -> Result<Vec<u8>> {
    ensure!(body.len() >= 7, "truncated sound");
    let flags = body[2];
    let rate = [5512u32, 11025, 22050, 44100][(flags >> 2 & 3) as usize];
    let channels = u16::from(1 + (flags & 1));
    let width = u16::from(1 + ((flags >> 1) & 1));
    let stride = width * channels;
    let frames = u32::from_le_bytes(body[3..7].try_into()?) as usize;
    let decoded;
    let pcm = match flags >> 4 {
        0 if width == 1 => &body[7..],
        3 => &body[7..],
        2 if width == 2 => {
            let (seek, mp3) = body[7..]
                .split_first_chunk()
                .context("missing MP3 seek count")?;
            let delay =
                usize::try_from(i16::from_le_bytes(*seek)).context("negative MP3 seek count")?;
            let mut child = ffmpeg()
                .args([
                    "-f",
                    "mp3",
                    "-i",
                    "pipe:0",
                    "-ac",
                    &channels.to_string(),
                    "-ar",
                    &rate.to_string(),
                    "-f",
                    "s16le",
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let mut input = child.stdin.take().unwrap();
            decoded = thread::scope(|s| {
                let writer = s.spawn(move || input.write_all(mp3));
                let result = child.wait_with_output();
                writer.join().unwrap()?;
                result
            })?;
            ensure!(decoded.status.success(), "invalid MP3 sound");
            let start = delay * stride as usize;
            decoded
                .stdout
                .get(start..start + frames * stride as usize)
                .context("truncated MP3 sound")?
        }
        codec => anyhow::bail!("unsupported SWF sound encoding {codec}"),
    };
    // Several original PCM headers overstate the payload by 1–3 samples.
    ensure!(
        !pcm.is_empty() && pcm.len().is_multiple_of(stride as usize),
        "invalid PCM frames"
    );
    let len = pcm.len() as u32;
    let mut wav = Vec::with_capacity(44 + pcm.len());
    wav.extend(b"RIFF");
    wav.extend((36 + len).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0");
    wav.extend(channels.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * stride as u32).to_le_bytes());
    wav.extend(stride.to_le_bytes());
    wav.extend((width * 8).to_le_bytes());
    wav.extend(b"data");
    wav.extend(len.to_le_bytes());
    wav.extend(pcm);
    Ok(wav)
}

fn sounds(cx: &Context) -> Result<()> {
    let dir = cx.out.join("audio/sounds");
    fs::create_dir_all(&dir)?;
    let mut names = BTreeSet::new();
    for file in ["sound", "sound_unit", "sound_weapon"] {
        let bank = swf::Movie::open(cx, file)?;
        let mut clips: HashMap<_, _> = swf::movie_tags(&bank.raw)?
            .into_iter()
            .filter(|(tag, _)| *tag == 14)
            .map(|(_, b)| (swf::u16(b), b))
            .collect();
        for (name, id) in bank.symbols {
            let Some(body) = clips.remove(&id) else {
                continue;
            };
            ensure!(
                name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && names.insert(format!("{name}.wav")),
                "invalid or duplicate sound {name}"
            );
            fs::write(
                dir.join(format!("{name}.wav")),
                clip(body).with_context(|| name)?,
            )?;
        }
        ensure!(clips.is_empty(), "unnamed sounds in {file}");
    }
    println!("{} sound effects", names.len());
    fs::write(
        cx.out.join("audio/sounds.txt"),
        names.into_iter().map(|n| n + "\n").collect::<String>(),
    )?;
    Ok(())
}

fn music(input: &Path, output: &Path) -> Result<()> {
    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=channels",
            "-of",
            "csv=p=0",
        ])
        .arg(input)
        .output()
        .context("running ffprobe")?;
    ensure!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    // ffprobe can append stream side data as extra CSV fields.
    let channels = std::str::from_utf8(&probe.stdout)?
        .split(',')
        .next()
        .unwrap()
        .trim();
    let bitrate = match channels {
        "1" => "64k",
        "2" => "128k",
        channels => anyhow::bail!("unexpected music channel count: {channels}"),
    };
    let encoded = ffmpeg()
        .arg("-i")
        .arg(input)
        .args([
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-c:a",
            "libopus",
            "-b:a",
            bitrate,
            "-vbr",
            "on",
            "-ar",
            "48000",
            "-frame_duration",
            "20",
        ])
        .arg(output)
        .output()?;
    ensure!(
        encoded.status.success(),
        "{}",
        String::from_utf8_lossy(&encoded.stderr)
    );
    Ok(())
}

pub fn run(cx: &Context) -> Result<()> {
    sounds(cx)?;
    let dir = cx.out.join("music");
    fs::create_dir_all(&dir)?;
    let tracks: Vec<String> = csv::Reader::from_path(cx.out.join("scene/tracks.csv"))?
        .deserialize()
        .collect::<csv::Result<_>>()?;
    thread::scope(|scope| -> Result<()> {
        let jobs: Vec<_> = tracks
            .chunks(tracks.len().div_ceil(3).max(1))
            .map(|chunk| {
                let dir = &dir;
                scope.spawn(move || -> Result<()> {
                    for track in chunk {
                        ensure!(!track.contains(['/', '\\', ':']), "invalid track {track}");
                        music(
                            &cx.input.join("Music").join(format!("{track}.mp3")),
                            &dir.join(format!("{track}.opus")),
                        )
                        .with_context(|| format!("encoding {track}"))?;
                    }
                    Ok(())
                })
            })
            .collect();
        for job in jobs {
            job.join().unwrap()?;
        }
        Ok(())
    })?;
    println!("{} music tracks", tracks.len());
    Ok(())
}
