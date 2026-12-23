use super::rig::*;
use crate::audio::dac::sim::{SimDac, Wrote};
use crate::audio::dac::Dac;
use crate::audio::{build_appsink_pipeline, configure_alsa_hwparams, WriterCommand};
use gstreamer as gst;
use gstreamer::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn bit_perfect_sends_a_16_bit_file_untouched() {
    let rig = Rig::new(&["S32LE", "S16LE"], &[44_100, 48_000]).bit_perfect();
    let a = clip(16, 48_000, 600, 1);
    rig.player.play_url(&a.uri(), None).unwrap();
    rig.wait("track-finished");
    let log = rig.dac.log();
    let start = find(&written(&log), &a.pcm).expect("the samples changed");
    assert!(log.contains(&Wrote::Open {
        format: "S16LE".into(),
        rate: 48_000,
        channels: 2
    }));
    assert_eq!(rig.count("audio-error"), 0);
    let events = rig.events();
    let (_, _, accepted) = events
        .iter()
        .find(|(name, ..)| name == "track-finished")
        .unwrap();
    assert!(
        *accepted >= start + a.pcm.len(),
        "it ended before its audio"
    );
}

#[test]
fn a_dac_without_16_bit_gets_the_track_padded() {
    let rig = Rig::new(&["S32LE"], &[48_000]).bit_perfect();
    let a = clip(16, 48_000, 300, 2);
    rig.player.play_url(&a.uri(), None).unwrap();
    rig.wait("track-finished");
    let padded: Vec<u8> = a.pcm.chunks(2).flat_map(|s| [0, 0, s[0], s[1]]).collect();
    assert!(find(&written(&rig.dac.log()), &padded).is_some());
}

#[test]
fn a_rate_the_simulated_dac_lacks_is_refused_as_a_real_one_would() {
    let rig = Rig::new(&["S16LE"], &[44_100]).bit_perfect();
    let a = clip(16, 48_000, 300, 4);
    rig.player.play_url(&a.uri(), None).unwrap();
    let error = rig.wait("audio-error");
    assert_eq!(error["kind"], "format_change_failed");
    assert_eq!(error["message"]["message"]["code"], "audio.rateUnsupported");
    assert_eq!(rig.count("track-finished"), 0);
}

#[test]
fn a_bare_writer_plays_what_it_is_fed_and_reports_the_end() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    let a = clip(16, 48_000, 200, 3);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.wait_written(&a.pcm);
    w.tx.send(WriterCommand::EndOfTrack {
        emit_finished: true,
        generation: 0,
    })
    .unwrap();
    w.wait("track-finished");
    assert_eq!(w.count("track-finished"), 1);
    assert_eq!(
        w.frames_written.load(Ordering::Relaxed) as usize,
        a.pcm.len() / 4,
        "silence is not counted as played"
    );

    let all = written(&w.dac.log());
    let end = find(&all, &a.pcm).expect("the track was written in one piece") + a.pcm.len();
    let (_, _, accepted) = w.events().pop().unwrap();
    assert!(
        (end..=all.len()).contains(&accepted),
        "an event carries how much the DAC had accepted by then"
    );
}

#[test]
fn a_bare_writer_follows_the_generation_and_volume_it_is_given() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, false);
    w.writer_gen.store(2, Ordering::Release);
    w.combined_vol.store(0.0_f32.to_bits(), Ordering::Relaxed);
    let muted = clip(16, 48_000, 100, 9);
    w.tx.send(data(&muted.pcm, &fmt, 2)).unwrap();
    let start = Instant::now();
    while (w.frames_written.load(Ordering::Relaxed) as usize) < muted.pcm.len() / 4 {
        assert!(start.elapsed() < Duration::from_secs(10), "nothing written");
        std::thread::sleep(Duration::from_millis(5));
    }

    w.combined_vol.store(1.0_f32.to_bits(), Ordering::Relaxed);
    let stale = clip(16, 48_000, 100, 10);
    let heard = clip(16, 48_000, 100, 11);
    w.tx.send(data(&stale.pcm, &fmt, 1)).unwrap();
    w.tx.send(data(&heard.pcm, &fmt, 2)).unwrap();
    w.wait_written(&heard.pcm);
    let all = written(&w.dac.log());
    assert!(find(&all, &stale.pcm).is_none(), "stale audio was written");
    assert!(find(&all, &muted.pcm).is_none(), "the volume was ignored");
}

/// A 16-bit 48 kHz stereo device, open and ready to be written to.
fn open_dac() -> (Dac, Arc<SimDac>) {
    let (device, sim) = sim_device(&["S16LE"], &[48_000]);
    let pcm = Dac::open(&device).unwrap();
    let fmt = configure_alsa_hwparams(&pcm, &pcm_format("S16LE", 48_000), true).unwrap();
    pcm.configured(&fmt);
    (pcm, sim)
}

fn dropped(sim: &SimDac) -> Vec<Vec<u8>> {
    sim.log()
        .into_iter()
        .filter_map(|w| match w {
            Wrote::Dropped(bytes) => Some(bytes),
            _ => None,
        })
        .collect()
}

/// Bytes of 16-bit 48 kHz stereo in `millis`.
fn bytes_in(millis: usize) -> usize {
    millis * 48 * 4
}

#[test]
fn the_simulated_dac_throws_away_what_a_drop_cuts() {
    let _turn = one_rig_at_a_time();
    let (pcm, sim) = open_dac();

    let cut = clip(16, 48_000, 400, 5).pcm;
    assert_eq!(pcm.io_bytes().writei(&cut).unwrap(), cut.len() / 4);
    pcm.drop().unwrap();
    let Some(Wrote::Dropped(lost)) = sim.log().pop() else {
        panic!("a drop with audio waiting must be the last thing logged");
    };
    assert!(cut.ends_with(&lost), "what is lost is the end");
    assert!(lost.len() > bytes_in(300), "{} bytes lost", lost.len());

    pcm.prepare().unwrap();
    let played = clip(16, 48_000, 100, 6).pcm;
    pcm.io_bytes().writei(&played).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    pcm.drop().unwrap();
    assert_eq!(dropped(&sim).len(), 1, "it had been played by then");

    assert_eq!(sim.written_len(), cut.len() + played.len());
}

#[test]
fn closing_the_simulated_dac_throws_away_what_was_not_played() {
    let _turn = one_rig_at_a_time();
    let (pcm, sim) = open_dac();
    let cut = clip(16, 48_000, 400, 7).pcm;
    pcm.io_bytes().writei(&cut).unwrap();
    drop(pcm);
    let lost = dropped(&sim);
    assert_eq!(lost.len(), 1);
    assert!(cut.ends_with(&lost[0]) && lost[0].len() > bytes_in(300));
}

#[test]
fn the_simulated_dac_holds_a_writer_back_at_real_time() {
    let _turn = one_rig_at_a_time();
    let (pcm, _sim) = open_dac();
    let noise = clip(16, 48_000, 1_000, 8).pcm;

    let start = Instant::now();
    for piece in noise.chunks(bytes_in(50)) {
        pcm.io_bytes().writei(piece).unwrap();
    }
    let took = start.elapsed();
    // The first 500 ms fill the ring at once, the rest waits.
    assert!(
        (Duration::from_millis(400)..Duration::from_millis(700)).contains(&took),
        "took {took:?}"
    );
    let waiting = pcm.delay().unwrap();
    assert!(
        (48 * 400..=48 * 500).contains(&waiting),
        "{waiting} frames waiting"
    );
}

#[test]
fn an_open_simulated_dac_is_busy_until_it_is_closed() {
    let _turn = one_rig_at_a_time();
    let (device, _sim) = sim_device(&["S16LE"], &[48_000]);
    let pcm = Dac::open(&device).unwrap();
    let refused = Dac::open(&device).err().expect("it is open already");
    assert_eq!(refused.errno(), libc::EBUSY);
    drop(pcm);
    Dac::open(&device).unwrap();
}

#[test]
fn a_dropped_simulated_dac_takes_nothing_until_it_is_prepared() {
    let _turn = one_rig_at_a_time();
    let (pcm, sim) = open_dac();
    let noise = clip(16, 48_000, 50, 21).pcm;
    pcm.drop().unwrap();
    let refused = pcm.io_bytes().writei(&noise).unwrap_err();
    assert_eq!(refused.errno(), libc::EBADFD);
    assert_eq!(sim.written_len(), 0);
    pcm.prepare().unwrap();
    pcm.io_bytes().writei(&noise).unwrap();
    assert_eq!(sim.written_len(), noise.len());
}

#[test]
fn outside_bit_perfect_a_rate_the_simulated_dac_lacks_is_refused_in_plain_text() {
    let _turn = one_rig_at_a_time();
    let (device, _sim) = sim_device(&["S16LE"], &[44_100]);
    let pcm = Dac::open(&device).unwrap();
    let refused = configure_alsa_hwparams(&pcm, &pcm_format("S16LE", 48_000), false);
    assert_eq!(refused.unwrap_err(), "set_rate(48000): not supported");
}

#[test]
#[should_panic(expected = "not done within 50ms")]
fn within_gives_up_on_a_call_that_hangs() {
    within(Duration::from_millis(50), || {
        std::thread::sleep(Duration::from_secs(1))
    });
}

#[test]
fn the_end_of_a_track_is_heard_before_the_device_is_closed() {
    let rig = Rig::new(&["S16LE"], &[48_000]).bit_perfect();
    let a = clip(16, 48_000, 900, 10);
    rig.player.play_url(&a.uri(), None).unwrap();
    rig.wait("track-finished");
    rig.player.stop().unwrap(); // what the interface does next
    for entry in rig.dac.log() {
        if let Wrote::Dropped(bytes) = entry {
            assert!(
                bytes.iter().all(|b| *b == 0),
                "{} bytes of the track were never played",
                bytes.len()
            );
        }
    }
}

fn end_of_track(generation: u64) -> WriterCommand {
    WriterCommand::EndOfTrack {
        emit_finished: true,
        generation,
    }
}

#[test]
fn a_pause_in_the_last_moment_holds_the_ending() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    w.tx.send(data(&clip(16, 48_000, 300, 11).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    w.paused.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        w.count("track-finished"),
        0,
        "the track ended under a paused player"
    );
    w.paused.store(false, Ordering::Release);
    w.wait("track-finished");
}

#[test]
fn a_seek_back_in_the_last_moment_takes_the_ending_back() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    w.tx.send(data(&clip(16, 48_000, 300, 16).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    let again = clip(16, 48_000, 300, 17);
    w.writer_gen.store(1, Ordering::Release);
    w.tx.send(WriterCommand::SeekFlush).unwrap();
    w.tx.send(data(&again.pcm, &fmt, 1)).unwrap();
    w.tx.send(end_of_track(1)).unwrap();
    w.wait("track-finished");
    assert!(
        find(&written(&w.dac.log()), &again.pcm).is_some(),
        "it ended before the audio the seek asked for"
    );
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(w.count("track-finished"), 1);
}

#[test]
fn a_stop_does_not_wait_for_a_paused_ending() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    w.tx.send(data(&clip(16, 48_000, 300, 18).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    w.paused.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(100));
    let start = Instant::now();
    drop(w);
    assert!(
        start.elapsed() < Duration::from_millis(300),
        "took {:?}",
        start.elapsed()
    );
}

#[test]
fn a_short_stall_puts_no_silence_into_a_full_buffer() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    let (a, b) = (clip(16, 48_000, 300, 12), clip(16, 48_000, 100, 13));
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    std::thread::sleep(Duration::from_millis(130)); // longer than two receive timeouts
    w.tx.send(data(&b.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-finished");
    let joined: Vec<u8> = [a.pcm.as_slice(), b.pcm.as_slice()].concat();
    assert!(
        find(&written(&w.dac.log()), &joined).is_some(),
        "silence went between two chunks"
    );
}

#[test]
fn a_track_started_over_another_keeps_its_start_and_its_end() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    // The writer is busy with one long chunk of the old track while the new track arrives whole.
    w.tx.send(data(&clip(16, 48_000, 1500, 14).pcm, &fmt, 0))
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let b = clip(16, 48_000, 200, 15);
    w.writer_gen.store(1, Ordering::Release);
    w.tx.send(WriterCommand::Flush).unwrap();
    w.writer_gen.store(2, Ordering::Release);
    w.tx.send(data(&b.pcm, &fmt, 2)).unwrap();
    w.tx.send(end_of_track(2)).unwrap();
    w.wait("track-finished");
    assert!(
        find(&written(&w.dac.log()), &b.pcm).is_some(),
        "the new track lost its audio"
    );
}

#[test]
fn a_track_played_over_another_is_heard_whole() {
    let rig = Rig::new(&["S16LE"], &[48_000]).bit_perfect();
    let old = clip(16, 48_000, 3_000, 20);
    for seed in 30..32 {
        rig.player.play_url(&old.uri(), None).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let new = clip(16, 48_000, 200, seed);
        rig.player.play_url(&new.uri(), None).unwrap();
        rig.wait("track-finished");
        assert!(
            find(&written(&rig.dac.log()), &new.pcm).is_some(),
            "the new track lost its audio"
        );
    }
    assert_eq!(rig.count("track-finished"), 2);
    assert_eq!(rig.count("audio-error"), 0);
}

#[test]
fn a_pipeline_being_closed_sends_nothing_more() {
    let _turn = one_rig_at_a_time();
    gst::init().unwrap();
    // Exclusive at a rate the DAC lacks also sends `Resampling`, bit-perfect
    // sends `PendingPromotion`.
    for (bit_perfect, rate) in [(false, 44_100), (true, 48_000)] {
        let a = clip(16, 48_000, 300, 19);
        let (tx, rx) = crossbeam_channel::unbounded();
        let (pipe, ..) = build_appsink_pipeline(
            &a.uri(),
            false,
            crate::proxy::Route::NoProxy,
            true,
            bit_perfect,
            tx,
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicU64::new(0)),
            Arc::new(AtomicU64::new(0)),
            &pcm_format("S16LE", rate),
            &["S16LE"],
            &[rate],
            Arc::new(Mutex::new(None)),
            Arc::new(Mutex::new(None)),
        )
        .unwrap();
        pipe.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let sent = rx.try_iter().count();
        within(Duration::from_secs(2), move || {
            pipe.set_state(gst::State::Null).unwrap();
        });
        assert_eq!(sent, 0, "bit_perfect={bit_perfect}: commands were sent");
        assert!(rx.try_recv().is_err(), "bit_perfect={bit_perfect}");
    }
}
