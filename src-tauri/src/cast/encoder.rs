use std::sync::atomic::{AtomicBool, Ordering};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

/// `appsrc ! flacenc ! appsink` for one cast stream. It only ever sees raw
/// PCM: libFLAC cannot survive a flush or a new segment mid-stream, and the
/// playback pipeline produces both (seeks, gapless boundaries).
pub struct FlacEncoder {
    pipeline: gst::Pipeline,
    src: gst_app::AppSrc,
    caps: gst::Caps,
    finishing: AtomicBool,
}

impl FlacEncoder {
    /// `on_bytes` gets each encoded chunk, the stream header first; `on_end`
    /// runs once the last chunk after `finish` has been delivered.
    pub fn new(
        caps: &gst::Caps,
        on_bytes: impl Fn(Vec<u8>) + Send + Sync + 'static,
        on_end: impl Fn() + Send + Sync + 'static,
    ) -> Result<FlacEncoder, String> {
        let pipeline = gst::Pipeline::new();
        let src = gst_app::AppSrc::builder()
            .caps(caps)
            .format(gst::Format::Time)
            .stream_type(gst_app::AppStreamType::Stream)
            .block(false)
            .max_bytes(0)
            .build();
        let flacenc = gst::ElementFactory::make("flacenc")
            .build()
            .map_err(|e| format!("Failed to create flacenc: {e}"))?;
        // Refused caps would otherwise fail inside the encoder's own
        // pipeline, where nothing reports it, and the stream stays silent.
        let accepts = flacenc
            .static_pad("sink")
            .is_some_and(|pad| pad.query_accept_caps(caps));
        if !accepts {
            return Err(format!("flacenc cannot encode {caps}"));
        }
        let sink = gst_app::AppSink::builder().sync(false).build();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                    let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                    on_bytes(map.as_slice().to_vec());
                    Ok(gst::FlowSuccess::Ok)
                })
                .eos(move |_| on_end())
                .build(),
        );
        let chain = [src.upcast_ref(), &flacenc, sink.upcast_ref()];
        pipeline
            .add_many(chain)
            .map_err(|e| format!("Failed to add encoder elements: {e}"))?;
        gst::Element::link_many(chain).map_err(|e| format!("Failed to link encoder: {e}"))?;
        if let Err(e) = pipeline.set_state(gst::State::Playing) {
            let _ = pipeline.set_state(gst::State::Null);
            return Err(format!("Failed to start encoder: {e}"));
        }
        Ok(FlacEncoder {
            pipeline,
            src,
            caps: caps.clone(),
            finishing: AtomicBool::new(false),
        })
    }

    pub fn caps(&self) -> &gst::Caps {
        &self.caps
    }

    pub fn push_pcm(&self, data: &[u8]) -> bool {
        self.src
            .push_buffer(gst::Buffer::from_slice(data.to_vec()))
            .is_ok()
    }

    /// Ends the FLAC stream. Encoding finishes in the background; the
    /// pipeline stops once its end has reached `on_end`.
    pub fn finish(&self) {
        if self.finishing.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.src.end_of_stream();
        let pipeline = self.pipeline.clone();
        std::thread::spawn(move || {
            if let Some(bus) = pipeline.bus() {
                let _ = bus.timed_pop_filtered(
                    gst::ClockTime::NONE,
                    &[gst::MessageType::Eos, gst::MessageType::Error],
                );
            }
            let _ = pipeline.set_state(gst::State::Null);
        });
    }
}

impl Drop for FlacEncoder {
    fn drop(&mut self) {
        if !self.finishing.load(Ordering::Acquire) {
            let _ = self.pipeline.set_state(gst::State::Null);
        }
    }
}

/// The raw PCM flacenc takes, for the playback side to negotiate towards.
pub fn encodable_caps() -> Option<gst::Caps> {
    gst::ElementFactory::find("flacenc")?
        .static_pad_templates()
        .into_iter()
        .find(|template| template.direction() == gst::PadDirection::Sink)
        .map(|template| template.caps())
}

/// Bytes per frame and sample rate of raw interleaved PCM caps.
pub fn pcm_layout(caps: &gst::CapsRef) -> Option<(u64, u32)> {
    let s = caps.structure(0)?;
    let bytes_per_sample = match s.get::<&str>("format").ok()? {
        "S8" | "U8" => 1,
        "S16LE" => 2,
        "S24LE" => 3,
        "S24_32LE" | "S32LE" | "F32LE" => 4,
        _ => return None,
    };
    let channels = s.get::<i32>("channels").ok()?;
    let rate = s.get::<i32>("rate").ok()?;
    let frame = u64::try_from(channels).ok()? * bytes_per_sample;
    (frame > 0 && rate > 0).then_some((frame, rate as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(format: &str, mask: bool) -> gst::Caps {
        let mut caps = gst::Caps::builder("audio/x-raw")
            .field("format", format)
            .field("layout", "interleaved")
            .field("rate", 44_100i32)
            .field("channels", 2i32);
        if mask {
            caps = caps.field("channel-mask", gst::Bitmask::new(0x3));
        }
        caps.build()
    }

    #[test]
    fn an_encoder_is_refused_for_caps_flac_cannot_take() {
        let _ = gst::init();
        assert!(FlacEncoder::new(&caps("S16LE", true), |_| {}, || {}).is_ok());
        assert!(FlacEncoder::new(&caps("S32LE", true), |_| {}, || {}).is_err());
        assert!(FlacEncoder::new(&caps("S16LE", false), |_| {}, || {}).is_err());
    }

    #[test]
    fn pcm_layout_reads_frame_size_and_rate() {
        let _ = gst::init();
        assert_eq!(pcm_layout(&caps("S16LE", true)), Some((4, 44_100)));
        assert_eq!(pcm_layout(&caps("S24LE", true)), Some((6, 44_100)));
        assert_eq!(pcm_layout(&caps("S24_32LE", true)), Some((8, 44_100)));
    }
}

#[cfg(test)]
pub mod test_support {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Decodes a whole FLAC stream: (sample format, interleaved sample bytes).
    pub fn decode_flac(bytes: Vec<u8>) -> (Option<String>, Vec<u8>) {
        let _ = gst::init();
        let pipe = gst::Pipeline::new();
        let src = gst_app::AppSrc::builder()
            .caps(&gst::Caps::builder("audio/x-flac").build())
            .build();
        let parse = gst::ElementFactory::make("flacparse").build().unwrap();
        let dec = gst::ElementFactory::make("flacdec").build().unwrap();
        let out: Arc<Mutex<(Option<String>, Vec<u8>)>> = Arc::default();
        let into = Arc::clone(&out);
        let sink = gst_app::AppSink::builder()
            .sync(false)
            .callbacks(
                gst_app::AppSinkCallbacks::builder()
                    .new_sample(move |sink| {
                        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                        let mut out = into.lock().unwrap();
                        if let Some(s) = sample.caps().and_then(|c| c.structure(0)) {
                            out.0 = s.get::<String>("format").ok();
                        }
                        let map = sample.buffer().unwrap().map_readable().unwrap();
                        out.1.extend_from_slice(map.as_slice());
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            )
            .build();
        let chain = [src.upcast_ref(), &parse, &dec, sink.upcast_ref()];
        pipe.add_many(chain).unwrap();
        gst::Element::link_many(chain).unwrap();
        src.push_buffer(gst::Buffer::from_slice(bytes)).unwrap();
        src.end_of_stream().unwrap();
        pipe.set_state(gst::State::Playing).unwrap();
        let msg = pipe
            .bus()
            .unwrap()
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(30),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("decode finished in time");
        if let gst::MessageView::Error(e) = msg.view() {
            panic!("decode error: {} ({:?})", e.error(), e.debug());
        }
        pipe.set_state(gst::State::Null).unwrap();
        let decoded = out.lock().unwrap().clone();
        decoded
    }
}
