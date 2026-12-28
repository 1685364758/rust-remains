//! Keep compressed Ogg packets resident. Decode one stereo frame at a time,
//! trimming encoder lookahead and final padding on every loop.
use bevy::{
    asset::{AssetLoader, LoadContext, io::Reader},
    audio::{ChannelCount, Decodable, SampleRate, Source},
    prelude::*,
};
use std::{
    io::{self, Cursor},
    num::NonZeroU16,
    sync::Arc,
    time::Duration,
};

const RATE: u32 = 48_000;
const FRAME: usize = 960; // packer uses 20 ms

#[derive(Asset, TypePath)]
pub(super) struct Song(Arc<Packets>);
struct Packets {
    frames: Vec<Vec<u8>>,
    skip: usize,
    end: usize,
}

#[derive(Default, TypePath)]
pub(super) struct Loader;
impl AssetLoader for Loader {
    type Asset = Song;
    type Settings = ();
    type Error = io::Error;
    fn extensions(&self) -> &[&str] {
        &["opus"]
    }
    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &(),
        _: &mut LoadContext<'_>,
    ) -> io::Result<Song> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        Song::parse(&bytes)
    }
}

impl Song {
    fn parse(bytes: &[u8]) -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid stereo Opus track");
        let mut input = ogg::reading::PacketReader::new(Cursor::new(bytes));
        let mut next = || input.read_packet_expected().map_err(|_| invalid());
        let header = next()?;
        let data = &header.data;
        if data.len() != 19 || !data.starts_with(b"OpusHead\x01\x02") || data[16..] != [0; 3] {
            return Err(invalid());
        }
        let skip = u16::from_le_bytes([data[10], data[11]]) as usize;
        if !next()?.data.starts_with(b"OpusTags") {
            return Err(invalid());
        }
        let mut frames = Vec::new();
        let end = loop {
            let p = next()?;
            if p.stream_serial() != header.stream_serial()
                || opus::packet::get_nb_samples(&p.data, RATE).ok() != Some(FRAME)
            {
                return Err(invalid());
            }
            let last = p.last_in_stream();
            let end = p.absgp_page() as usize;
            frames.push(p.data);
            if last {
                break end;
            }
        };
        if end <= skip || end > frames.len() * FRAME || end <= (frames.len() - 1) * FRAME {
            return Err(invalid());
        }
        Ok(Self(Arc::new(Packets { frames, skip, end })))
    }
}

pub(super) struct Stream {
    source: Arc<Packets>,
    decoder: opus::Decoder,
    plays: Option<NonZeroU16>,
    packet: usize,
    samples: [f32; FRAME * 2],
    pos: usize,
    limit: usize,
}

impl Decodable for Song {
    type Decoder = Stream;
    fn decoder(&self) -> Stream {
        self.stream(None)
    }
}

impl Song {
    pub(super) fn stream(&self, plays: Option<NonZeroU16>) -> Stream {
        Stream {
            source: self.0.clone(),
            decoder: opus::Decoder::new(RATE, opus::Channels::Stereo).expect("valid Opus format"),
            plays,
            packet: 0,
            samples: [0.; FRAME * 2],
            pos: 0,
            limit: 0,
        }
    }
}

impl Iterator for Stream {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        while self.pos >= self.limit {
            if self.packet == self.source.frames.len() {
                if let Some(left) = self.plays {
                    self.plays = Some(NonZeroU16::new(left.get() - 1)?);
                }
                self.decoder.reset_state().ok()?;
                self.packet = 0;
            }
            let start = self.packet * FRAME;
            let count = self
                .decoder
                .decode_float(&self.source.frames[self.packet], &mut self.samples, false)
                .ok()?;
            self.pos = self.source.skip.saturating_sub(start) * 2;
            self.limit = count.min(self.source.end - start) * 2;
            self.packet += 1;
        }
        self.pos += 1;
        Some(self.samples[self.pos - 1])
    }
}

impl Source for Stream {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> ChannelCount {
        ChannelCount::new(2).unwrap()
    }
    fn sample_rate(&self) -> SampleRate {
        SampleRate::new(RATE).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[test]
fn finite_streams_stop_at_the_trimmed_boundary_without_restarting() {
    // One 20 ms Opus silence packet. Keep both the start and end trims
    // nonzero to exercise the exact boundary between consecutive passes.
    let song = Song(Arc::new(Packets {
        frames: vec![vec![0xf8, 0xff, 0xfe]],
        skip: 120,
        end: 840,
    }));
    let samples = (840 - 120) * 2;
    for count in [1, 3] {
        let mut stream = song.stream(NonZeroU16::new(count));
        let expected = samples * usize::from(count);
        assert_eq!(stream.by_ref().take(expected + 1).count(), expected);
        assert!(stream.next().is_none());
        assert!(stream.next().is_none());
    }
    assert_eq!(song.decoder().take(samples * 4).count(), samples * 4);
}

#[test]
#[ignore = "requires packed audio"]
fn music_roundtrip() {
    let pack = crate::content::Pack::open(
        std::path::Path::new(crate::content::TEST_ROOT).join(crate::content::AUDIO),
    )
    .unwrap();
    let mut tracks = 0;
    for (key, _, _) in pack.contents().filter(|(k, _, _)| k.starts_with("music/")) {
        let song = Song::parse(&pack.read(key).unwrap()).unwrap();
        let n = (song.0.end - song.0.skip) * 2;
        let mut stream = song.decoder();
        let prefix = stream.by_ref().take(2048).collect::<Vec<_>>();
        assert_eq!(
            stream
                .by_ref()
                .take(n - 2048)
                .filter(|s| s.is_finite())
                .count(),
            n - 2048,
            "{key}"
        );
        assert_eq!(prefix, stream.take(2048).collect::<Vec<_>>(), "{key}");
        tracks += 1;
    }
    assert!(tracks > 0);
}
