use super::rig::*;
use super::{wait_open_fmt, DeckShared};
use crate::audio::dac::sim::{SimDac, Wrote};
use crate::audio::dac::Dac;
use crate::audio::{build_appsink_pipeline, configure_alsa_hwparams, PcmFormat, WriterCommand};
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

/// A 16-bit 48 kHz writer on a DAC with hardware pause.
fn pausing_writer() -> (WriterRig, PcmFormat) {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    w.dac.let_it_pause();
    (w, fmt)
}

/// Pauses the writer for a second and asserts that the DAC stands still;
/// returns the bytes it holds.
fn pause_and_see_it_stand_still(w: &WriterRig) -> usize {
    w.paused.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(150)); // the writer looks every 50 ms
    let held = w.dac.unplayed();
    assert!(held > 0, "nothing is left to hold");
    std::thread::sleep(Duration::from_millis(850));
    assert_eq!(w.dac.unplayed(), held, "it played on while paused");
    held
}

#[test]
fn a_pause_in_the_last_moment_freezes_a_dac_that_can_pause() {
    let (w, fmt) = pausing_writer();
    let a = clip(16, 48_000, 400, 22).pcm;
    w.tx.send(data(&a, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    let held = pause_and_see_it_stand_still(&w);
    assert_eq!(w.count("track-finished"), 0);
    let log = written(&w.dac.log());
    // The track and its 550 ms tail are all in the device once all but its
    // 500 ms buffer has been played.
    let due = find(&log, &a).unwrap() + a.len() + bytes_in(50);
    let left = due.saturating_sub(log.len() - held) / bytes_in(1);
    let resumed = Instant::now();
    w.paused.store(false, Ordering::Release);
    w.wait("track-finished");
    assert!(
        resumed.elapsed() + Duration::from_millis(5) >= Duration::from_millis(left as u64),
        "ended {:?} after the resume with {left} ms still to play",
        resumed.elapsed()
    );
}

#[test]
fn a_pause_before_the_next_track_freezes_a_dac_that_can_pause() {
    let (w, fmt) = pausing_writer();
    let (a, b) = (clip(16, 48_000, 700, 23), clip(16, 48_000, 300, 24));
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.wait_written(&a.pcm);
    w.paused.store(true, Ordering::Release);
    w.tx.send(end_of_track(0)).unwrap();
    pause_and_see_it_stand_still(&w);
    assert_eq!(w.count("track-advanced"), 0);
    w.paused.store(false, Ordering::Release);
    w.wait_written(&[a.pcm.as_slice(), b.pcm.as_slice()].concat());
}

#[test]
fn a_seek_out_of_a_frozen_ending_sets_the_dac_going_again() {
    let (w, fmt) = pausing_writer();
    w.tx.send(data(&clip(16, 48_000, 400, 25).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    pause_and_see_it_stand_still(&w);
    w.writer_gen.store(1, Ordering::Release);
    let rest = clip(16, 48_000, 300, 26);
    w.paused.store(false, Ordering::Release);
    w.tx.send(data(&rest.pcm, &fmt, 1)).unwrap();
    w.tx.send(end_of_track(1)).unwrap();
    w.wait("track-finished");
    assert!(find(&written(&w.dac.log()), &rest.pcm).is_some());
    assert_eq!(w.count("track-finished"), 1);
}

#[test]
fn a_stop_lets_nothing_more_out_of_a_frozen_dac() {
    let (w, fmt) = pausing_writer();
    w.tx.send(data(&clip(16, 48_000, 400, 27).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    let held = pause_and_see_it_stand_still(&w);
    let dac = Arc::clone(&w.dac);
    drop(w);
    assert_eq!(dropped(&dac).last().map(Vec::len), Some(held));
}

#[test]
fn a_pause_inside_a_track_freezes_a_dac_that_can_pause() {
    let (w, fmt) = pausing_writer();
    let a = clip(16, 48_000, 900, 28);
    let (first, second) = a.pcm.split_at(bytes_in(600));
    w.tx.send(data(first, &fmt, 0)).unwrap();
    w.wait_written(first);
    w.paused.store(true, Ordering::Release);
    w.tx.send(data(second, &fmt, 0)).unwrap();
    pause_and_see_it_stand_still(&w);
    w.paused.store(false, Ordering::Release);
    w.wait_written(&a.pcm);
    assert!(dropped(&w.dac).is_empty());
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
    let (a, b) = (clip(16, 48_000, 450, 12), clip(16, 48_000, 100, 13));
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
fn a_hint_of_a_track_no_longer_playing_changes_nothing() {
    // Arriving in the main loop, behind a Flush, and between tracks.
    for idle in [false, true] {
        let (w, fmt) = switching_writer(true);
        if idle {
            w.tx.send(data(&clip(16, 48_000, 100, 31).pcm, &fmt, 0))
                .unwrap();
            w.tx.send(end_of_track(0)).unwrap();
            w.wait("track-finished");
            w.writer_gen.store(2, Ordering::Release);
        } else {
            w.writer_gen.store(2, Ordering::Release);
            w.tx.send(WriterCommand::Flush).unwrap();
        }
        let hint =
            |rate, generation| WriterCommand::FormatHint(pcm_format("S16LE", rate), generation);
        w.tx.send(hint(96_000, 1)).unwrap();
        w.tx.send(WriterCommand::Resampling {
            from: 192_000,
            to: 96_000,
            generation: 1,
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(400));
        let rates =
            |w: &WriterRig| -> Vec<u32> { opens(&w.dac.log()).into_iter().map(|o| o.2).collect() };
        assert_eq!(rates(&w), [48_000], "idle={idle}: reopened by an old hint");
        assert_eq!(w.count("audio-resampled"), 0, "idle={idle}");

        w.tx.send(hint(96_000, 2)).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(rates(&w), [48_000, 96_000], "idle={idle}: a current one");
    }
}

#[test]
fn hints_of_the_track_that_took_over_follow_its_own_clock() {
    let (w, fmt) = switching_writer(true);
    w.writer_gen.store(5, Ordering::Release);
    let (deck, deck_gen) = w.arm(7, 3, 1.0);
    w.tx.send(data(&clip(16, 48_000, 300, 32).pcm, &fmt, 5))
        .unwrap();
    w.tx.send(end_of_track(5)).unwrap();
    w.wait("track-advanced");
    // Late, from the first track: ahead of the deck's clock, still old.
    let other = |rate| pcm_format("S24LE", rate);
    w.tx.send(WriterCommand::FormatHint(other(48_000), 5))
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(opens(&w.dac.log()).len(), 1);
    deck.send(WriterCommand::FormatHint(other(96_000), 3))
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(opens(&w.dac.log()).len(), 2);
    deck_gen.store(6, Ordering::Release);
    deck.send(WriterCommand::FormatHint(other(48_000), 3))
        .unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(opens(&w.dac.log()).len(), 2);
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
            None,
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

// The writer switching to an armed deck.

/// A 16-bit 48 kHz writer on a DAC that takes everything these tests send.
fn switching_writer(bit_perfect: bool) -> (WriterRig, PcmFormat) {
    let fmt = pcm_format("S16LE", 48_000);
    let formats = ["S32LE", "S24LE", "S16LE"];
    let w = WriterRig::new(&formats, &[48_000, 96_000], &fmt, bit_perfect);
    (w, fmt)
}

/// Every open: how many bytes had been written before it, its format and rate.
fn opens(log: &[Wrote]) -> Vec<(usize, String, u32)> {
    let mut before = 0;
    let mut opens = Vec::new();
    for entry in log {
        match entry {
            Wrote::Open { format, rate, .. } => opens.push((before, format.clone(), *rate)),
            Wrote::Bytes(bytes) => before += bytes.len(),
            Wrote::Dropped(_) => {}
        }
    }
    opens
}

fn assert_only_silence_dropped(w: &WriterRig) {
    for lost in dropped(&w.dac) {
        assert!(
            lost.iter().all(|b| *b == 0),
            "{} bytes were never played",
            lost.len()
        );
    }
}

/// How many bytes the DAC had accepted when the nth event of that name came.
fn accepted_at(w: &WriterRig, event: &str, nth: usize) -> usize {
    w.events()
        .iter()
        .filter(|(name, ..)| name == event)
        .nth(nth)
        .unwrap_or_else(|| panic!("no {event} number {nth}"))
        .2
}

/// Blocks until the writer has played `last` and is waiting behind it.
fn wait_for_the_tail(w: &WriterRig, last: &[u8]) {
    w.wait_written(&[last, &vec![0; bytes_in(50)]].concat());
}

fn armed_id(w: &WriterRig) -> Option<u64> {
    w.shared.slot.lock().unwrap().armed.as_ref().map(|d| d.id)
}

fn open_fmt(w: &WriterRig) -> Option<PcmFormat> {
    w.shared.open_fmt.lock().unwrap().clone()
}

#[test]
fn two_tracks_in_one_format_join_with_nothing_between() {
    for bit_perfect in [true, false] {
        let (w, fmt) = switching_writer(bit_perfect);
        let (a, b) = (clip(16, 48_000, 700, 100), clip(16, 48_000, 300, 101));
        let (deck, _) = w.arm(7, 0, 1.0);
        deck.send(data(&b.pcm, &fmt, 0)).unwrap();
        deck.send(end_of_track(0)).unwrap();
        w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
        w.tx.send(end_of_track(0)).unwrap();
        w.wait("track-finished");

        let log = w.dac.log();
        let joined = [a.pcm.as_slice(), b.pcm.as_slice()].concat();
        let start = find(&written(&log), &joined).expect("something went between the tracks");
        assert!(opens(&log).iter().all(|(at, ..)| *at <= start));
        let names: Vec<_> = w.events().into_iter().map(|(name, ..)| name).collect();
        assert_eq!(names, ["track-advanced", "track-finished"]);
        assert_eq!(w.events()[0].1["trackId"], 7);
        assert_eq!(
            accepted_at(&w, "track-advanced", 0),
            start + a.pcm.len(),
            "announced away from the join"
        );
        assert_eq!(
            w.frames_written.load(Ordering::Relaxed) as usize,
            b.pcm.len() / 4
        );
        assert_eq!(w.shared.slot.lock().unwrap().promoted, Some(7));
        assert_eq!(
            w.wakes.load(Ordering::Relaxed),
            1,
            "the worker was not told"
        );
    }
}

#[test]
fn a_track_in_another_format_waits_for_the_end_of_the_first() {
    let (w, fmt) = switching_writer(true);
    let fmt24 = pcm_format("S24LE", 48_000);
    let (a, b) = (clip(16, 48_000, 700, 102), clip(24, 48_000, 300, 103));
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&b.pcm, &fmt24, 0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-advanced");
    w.wait_written(&b.pcm);

    assert_only_silence_dropped(&w);
    let log = w.dac.log();
    let all = written(&log);
    let a_end = find(&all, &a.pcm).unwrap() + a.pcm.len();
    let after: Vec<_> = opens(&log).into_iter().filter(|o| o.0 >= a_end).collect();
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!((after[0].1.as_str(), after[0].2), ("S24LE", 48_000));
    assert!(accepted_at(&w, "track-advanced", 0) <= find(&all, &b.pcm).unwrap());
    assert_eq!(w.count("track-finished"), 0);
}

#[test]
fn a_next_track_the_dac_refuses_leaves_the_first_to_end_normally() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S32LE", "S24LE", "S16LE"], &[48_000], &fmt, true);
    let (a, b) = (clip(16, 48_000, 700, 104), clip(16, 96_000, 300, 105));
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&b.pcm, &pcm_format("S16LE", 96_000), 0))
        .unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-finished");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(w.count("track-finished"), 1);
    assert_eq!(w.count("track-advanced"), 0);
    assert_eq!(w.count("audio-error"), 0);
    assert_only_silence_dropped(&w);
    let last = opens(&w.dac.log()).pop().unwrap();
    assert_eq!((last.1.as_str(), last.2), ("S16LE", 48_000));
}

#[test]
fn a_stale_hint_does_not_reopen_the_device_after_a_join() {
    let (w, fmt) = switching_writer(true);
    let (a, b) = (clip(16, 48_000, 700, 106), clip(16, 48_000, 300, 107));
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(WriterCommand::FormatHint(pcm_format("S16LE", 96_000), 0))
        .unwrap();
    deck.send(WriterCommand::FormatHint(fmt.clone(), 0))
        .unwrap();
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-advanced");
    w.wait_written(&[a.pcm.as_slice(), b.pcm.as_slice()].concat());
    let log = w.dac.log();
    let start = find(&written(&log), &a.pcm).unwrap();
    assert!(opens(&log).iter().all(|(at, ..)| *at <= start));
}

#[test]
fn a_next_track_with_no_audio_yet_takes_over_once_the_first_is_heard() {
    let (w, fmt) = switching_writer(true);
    let (a, b) = (clip(16, 48_000, 300, 108), clip(16, 48_000, 300, 109));
    let (deck, _) = w.arm(7, 0, 1.0);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    let start = Instant::now();
    w.wait("track-advanced");
    assert!(start.elapsed() < Duration::from_secs(2));
    let a_end = find(&written(&w.dac.log()), &a.pcm).unwrap() + a.pcm.len();
    assert!(
        accepted_at(&w, "track-advanced", 0) >= a_end + bytes_in(500),
        "it took over before the first was heard"
    );
    assert_eq!(w.count("track-finished"), 0);
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    deck.send(end_of_track(0)).unwrap();
    w.wait("track-finished");
    let log = w.dac.log();
    assert!(find(&written(&log), &b.pcm).is_some());
    assert_eq!(opens(&log).len(), 1);
}

#[test]
fn a_slow_next_track_takes_over_the_moment_its_audio_is_there() {
    let (w, fmt) = switching_writer(true);
    let (a, b) = (clip(16, 48_000, 300, 110), clip(16, 48_000, 300, 111));
    let (deck, _) = w.arm(7, 0, 1.0);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    wait_for_the_tail(&w, &a.pcm);
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    w.wait_written(&b.pcm);
    let all = written(&w.dac.log());
    let a_end = find(&all, &a.pcm).unwrap() + a.pcm.len();
    let gap = find(&all, &b.pcm).unwrap() - a_end;
    assert!(gap < bytes_in(500), "{gap} bytes of silence");
}

#[test]
fn a_next_track_that_went_away_is_not_waited_for() {
    let (w, fmt) = switching_writer(true);
    let (deck, _) = w.arm(7, 0, 1.0);
    drop(deck);
    w.tx.send(data(&clip(16, 48_000, 300, 112).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-finished");
    assert_eq!(w.count("track-advanced"), 0);
}

#[test]
fn a_next_track_without_any_audio_is_passed_through() {
    let (w, fmt) = switching_writer(true);
    let a = clip(16, 48_000, 300, 113);
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(end_of_track(0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-advanced");
    w.wait("track-finished");
    let a_end = find(&written(&w.dac.log()), &a.pcm).unwrap() + a.pcm.len();
    assert_eq!(accepted_at(&w, "track-advanced", 0), a_end);
    assert!(accepted_at(&w, "track-finished", 0) >= a_end + bytes_in(500));
}

#[test]
fn a_paused_player_does_not_move_to_the_next_track() {
    let (w, fmt) = switching_writer(true);
    let a = clip(16, 48_000, 700, 114);
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&clip(16, 48_000, 300, 115).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.wait_written(&a.pcm);
    w.paused.store(true, Ordering::Release);
    w.tx.send(end_of_track(0)).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.count("track-advanced"), 0);
    w.paused.store(false, Ordering::Release);
    w.wait("track-advanced");
}

#[test]
fn a_pause_while_the_first_track_plays_out_holds_the_change_of_format() {
    let (w, fmt) = switching_writer(true);
    let (a, b) = (clip(16, 48_000, 700, 143), clip(24, 48_000, 300, 144));
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&b.pcm, &pcm_format("S24LE", 48_000), 0))
        .unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait_written(&a.pcm);
    w.paused.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.count("track-advanced"), 0);
    assert_eq!(opens(&w.dac.log()).len(), 1);
    w.paused.store(false, Ordering::Release);
    w.wait("track-advanced");
    w.wait_written(&b.pcm);
    assert_only_silence_dropped(&w);
}

#[test]
fn an_ending_a_seek_overtook_does_not_switch() {
    let (w, fmt) = switching_writer(true);
    let a = clip(16, 48_000, 700, 116);
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&clip(16, 48_000, 300, 117).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.wait_written(&a.pcm);
    w.writer_gen.store(1, Ordering::Release);
    w.tx.send(end_of_track(0)).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.count("track-advanced"), 0);
    assert_eq!(armed_id(&w), Some(7));
}

#[test]
fn a_late_end_of_the_first_track_does_not_end_the_second() {
    let (w, fmt) = switching_writer(true);
    w.writer_gen.store(5, Ordering::Release);
    let (a, b) = (clip(16, 48_000, 700, 118), clip(16, 48_000, 1_500, 119));
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 5)).unwrap();
    w.tx.send(end_of_track(5)).unwrap();
    w.wait("track-advanced");
    w.tx.send(end_of_track(5)).unwrap();
    w.wait_written(&b.pcm);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.count("track-finished"), 0);
    deck.send(end_of_track(0)).unwrap();
    w.wait("track-finished");
}

#[test]
fn normalization_changes_on_the_first_sample_of_the_next_track() {
    let (w, fmt) = switching_writer(false);
    let (a, b) = (clip(16, 48_000, 700, 120), clip(16, 48_000, 300, 121));
    // The user's volume is a half; only the second track has a gain of its own.
    w.shared
        .user_amp
        .store(0.5_f32.to_bits(), Ordering::Relaxed);
    w.combined_vol.store(0.5_f32.to_bits(), Ordering::Relaxed);
    let (deck, _) = w.arm(7, 0, 0.5);
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    for piece in a.pcm.chunks(bytes_in(50)) {
        w.tx.send(data(piece, &fmt, 0)).unwrap();
    }
    w.tx.send(end_of_track(0)).unwrap();
    let scaled = |pcm: &[u8], by: f32| -> Vec<u8> {
        let samples = pcm.chunks(2).map(|s| i16::from_le_bytes([s[0], s[1]]));
        samples
            .flat_map(|s| ((s as f32 * by).round() as i16).to_le_bytes())
            .collect()
    };
    w.wait_written(&[scaled(&a.pcm, 0.5), scaled(&b.pcm, 0.25)].concat());
    assert_eq!(f32::from_bits(w.combined_vol.load(Ordering::Relaxed)), 0.25);
}

#[test]
fn bit_perfect_never_scales_the_next_track() {
    let (w, fmt) = switching_writer(true);
    let (a, b) = (clip(16, 48_000, 700, 122), clip(16, 48_000, 300, 123));
    let (deck, _) = w.arm(7, 0, 0.5);
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-advanced");
    w.wait_written(&[a.pcm.as_slice(), b.pcm.as_slice()].concat());
    assert_eq!(f32::from_bits(w.combined_vol.load(Ordering::Relaxed)), 1.0);
}

#[test]
fn a_new_play_drops_the_track_that_took_over() {
    let (w, fmt) = switching_writer(true);
    let (b1, b2) = (clip(16, 48_000, 300, 125), clip(16, 48_000, 300, 126));
    let c = clip(16, 48_000, 300, 127);
    let (deck, deck_gen) = w.arm(7, 0, 1.0);
    deck.send(data(&b1.pcm, &fmt, 0)).unwrap();
    w.tx.send(data(&clip(16, 48_000, 700, 124).pcm, &fmt, 0))
        .unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-advanced");
    deck_gen.store(1, Ordering::Release);
    w.tx.send(WriterCommand::Flush).unwrap();
    w.tx.send(data(&c.pcm, &fmt, 1)).unwrap();
    w.tx.send(end_of_track(1)).unwrap();
    let _ = deck.send(data(&b2.pcm, &fmt, 0));
    w.wait("track-finished");
    let all = written(&w.dac.log());
    assert!(find(&all, &c.pcm).is_some(), "the new track lost its audio");
    assert!(find(&all, &b2.pcm).is_none());
    assert!(
        deck.send(end_of_track(0)).is_err(),
        "the old track's channel is still held"
    );
}

#[test]
fn a_seek_while_waiting_for_the_next_track_does_not_switch() {
    let (w, fmt) = switching_writer(true);
    let (a, b) = (clip(16, 48_000, 700, 128), clip(16, 48_000, 300, 129));
    let (deck, _) = w.arm(7, 0, 1.0);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    wait_for_the_tail(&w, &a.pcm);
    w.writer_gen.store(1, Ordering::Release);
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(w.count("track-advanced"), 0);
    assert_eq!(armed_id(&w), Some(7));

    // It is still the next track once the audio the seek asked for ends.
    let rest = clip(16, 48_000, 300, 130);
    w.tx.send(WriterCommand::SeekFlush).unwrap();
    w.tx.send(data(&rest.pcm, &fmt, 1)).unwrap();
    w.tx.send(end_of_track(1)).unwrap();
    w.wait("track-advanced");
    w.wait_written(&[rest.pcm.as_slice(), b.pcm.as_slice()].concat());
}

#[test]
fn a_seek_while_waiting_for_the_next_track_is_answered_at_once() {
    let (w, fmt) = switching_writer(true);
    let (a, rest) = (clip(16, 48_000, 700, 145), clip(16, 48_000, 300, 146));
    let (_deck, _) = w.arm(7, 0, 1.0);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    wait_for_the_tail(&w, &a.pcm);
    w.writer_gen.store(1, Ordering::Release);
    w.tx.send(WriterCommand::SeekFlush).unwrap();
    w.tx.send(data(&rest.pcm, &fmt, 1)).unwrap();
    w.wait_written(&rest.pcm);
    let all = written(&w.dac.log());
    let a_end = find(&all, &a.pcm).unwrap() + a.pcm.len();
    let gap = find(&all, &rest.pcm).unwrap() - a_end;
    assert!(gap < bytes_in(400), "{gap} bytes of silence came first");
}

#[test]
fn a_bit_depth_note_of_the_first_track_is_not_told_of_the_next() {
    let (w, fmt) = switching_writer(true);
    let (a, b) = (clip(16, 48_000, 700, 147), clip(16, 48_000, 300, 148));
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&b.pcm, &fmt, 0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(WriterCommand::PendingPromotion {
        from: "S24LE".into(),
        generation: 0,
    })
    .unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-advanced");
    w.wait_written(&b.pcm);
    assert_eq!(w.count("audio-bit-depth-changed"), 0);
}

#[test]
fn the_open_format_is_known_only_while_a_track_has_audio_out() {
    let (w, fmt) = switching_writer(true);
    let a = clip(16, 48_000, 300, 131);
    assert_eq!(open_fmt(&w), None);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.wait_written(&a.pcm);
    assert_eq!(open_fmt(&w), Some(fmt.clone()));
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-finished");
    assert_eq!(open_fmt(&w), None);

    let again = clip(16, 48_000, 300, 132);
    w.tx.send(data(&again.pcm, &fmt, 0)).unwrap();
    w.wait_written(&again.pcm);
    assert_eq!(open_fmt(&w), Some(fmt.clone()), "started from idle");
    w.tx.send(WriterCommand::Flush).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(open_fmt(&w), None);

    let fmt24 = pcm_format("S24LE", 48_000);
    let b = clip(24, 48_000, 300, 133);
    let (deck, _) = w.arm(7, 0, 1.0);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    // Late, so that the switch comes before its first audio.
    w.wait("track-advanced");
    assert_eq!(open_fmt(&w), None);
    deck.send(data(&b.pcm, &fmt24, 0)).unwrap();
    w.wait_written(&b.pcm);
    assert_eq!(open_fmt(&w), Some(fmt24));
}

#[test]
fn a_third_track_joins_the_second() {
    let (w, fmt) = switching_writer(true);
    // The decks' clocks are behind the first track's.
    w.writer_gen.store(5, Ordering::Release);
    let a = clip(16, 48_000, 700, 134);
    let (b, c) = (clip(16, 48_000, 1_500, 135), clip(16, 48_000, 300, 136));
    let (deck_b, _) = w.arm(7, 0, 1.0);
    for piece in b.pcm.chunks(bytes_in(50)) {
        deck_b.send(data(piece, &fmt, 0)).unwrap();
    }
    deck_b.send(end_of_track(0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 5)).unwrap();
    w.tx.send(end_of_track(5)).unwrap();
    w.wait("track-advanced");
    let (deck_c, _) = w.arm(8, 0, 1.0);
    deck_c.send(data(&c.pcm, &fmt, 0)).unwrap();
    deck_c.send(end_of_track(0)).unwrap();
    assert_eq!(w.wait("track-advanced")["trackId"], 8);
    w.wait("track-finished");
    assert_eq!(w.count("track-finished"), 1);
    let all = [a.pcm.as_slice(), &b.pcm, &c.pcm].concat();
    assert!(find(&written(&w.dac.log()), &all).is_some());
}

#[test]
fn a_next_track_replaced_or_cleared_during_the_tail_is_not_played() {
    let (w, fmt) = switching_writer(true);
    let (a, c) = (clip(16, 48_000, 700, 137), clip(16, 48_000, 700, 138));
    let fmt96 = pcm_format("S16LE", 96_000);
    let b = clip(16, 96_000, 300, 139);
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&b.pcm, &fmt96, 0)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    wait_for_the_tail(&w, &a.pcm);
    let (deck, _) = w.arm(8, 0, 1.0);
    deck.send(data(&c.pcm, &fmt, 0)).unwrap();
    assert_eq!(w.wait("track-advanced")["trackId"], 8);
    w.wait_written(&c.pcm);
    assert_eq!(opens(&w.dac.log()).len(), 1);

    let (gone, _) = w.arm(9, 0, 1.0);
    gone.send(data(&b.pcm, &fmt96, 0)).unwrap();
    deck.send(end_of_track(0)).unwrap();
    wait_for_the_tail(&w, &c.pcm);
    w.shared.slot.lock().unwrap().armed = None;
    w.wait("track-finished");
    assert_eq!(w.count("track-advanced"), 1);
    assert!(find(&written(&w.dac.log()), &b.pcm).is_none());
}

#[test]
fn a_stop_is_not_held_up_by_a_next_track_or_by_a_busy_worker() {
    // Waiting for a slow deck, then waiting for the slot.
    for worker_busy in [false, true] {
        let (w, fmt) = switching_writer(true);
        let shared = Arc::clone(&w.shared);
        let (_deck, _) = w.arm(7, 0, 1.0);
        let held = worker_busy.then(|| shared.slot.lock().unwrap());
        w.tx.send(data(&clip(16, 48_000, 300, 140).pcm, &fmt, 0))
            .unwrap();
        w.tx.send(end_of_track(0)).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let start = Instant::now();
        drop(w);
        assert!(
            start.elapsed() < Duration::from_millis(300),
            "worker_busy={worker_busy}: took {:?}",
            start.elapsed()
        );
        drop(held);
    }
}

#[test]
fn a_command_the_worker_is_handling_comes_before_the_switch() {
    for seek in [false, true] {
        let (w, fmt) = switching_writer(true);
        let (deck, _) = w.arm(7, 0, 1.0);
        deck.send(data(&clip(16, 48_000, 300, 142).pcm, &fmt, 0))
            .unwrap();
        w.tx.send(data(&clip(16, 48_000, 300, 141).pcm, &fmt, 0))
            .unwrap();
        // The worker has the slot when the track ends, and what it does under
        // it takes effect while the writer waits.
        let held = w.shared.slot.lock().unwrap();
        w.tx.send(end_of_track(0)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        if seek {
            w.writer_gen.store(1, Ordering::Release);
        } else {
            w.paused.store(true, Ordering::Release);
        }
        drop(held);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(w.count("track-advanced"), 0, "seek={seek}");
        assert_eq!(armed_id(&w), Some(7), "seek={seek}");
    }
}

// The next track's pipeline.

/// Each 16-bit sample as the top bytes of a wider one.
fn padded(pcm: &[u8], zeros: usize) -> Vec<u8> {
    pcm.chunks(2)
        .flat_map(|s| [&[0, 0][..zeros], s].concat())
        .collect()
}

#[test]
fn a_16_bit_track_is_padded_to_join_a_24_bit_one() {
    let a = clip(16, 48_000, 300, 200);
    let open = pcm_format("S24LE", 48_000);
    // On the second DAC a 16-bit track goes out padded whatever happens.
    for dac in [&["S32LE", "S24LE", "S16LE"][..], &["S32LE", "S24LE"]] {
        for dash in [false, true] {
            let (formats, audio) = decoded(&a, dac, &[48_000], dash, false, Some(&open));
            assert_eq!(formats, ["S24LE@48000"], "dash={dash} {dac:?}");
            assert!(audio == padded(&a.pcm, 1), "dash={dash} {dac:?}");
        }
    }
}

#[test]
fn a_24_bit_track_is_not_cut_to_join_a_16_bit_one() {
    let a = clip(24, 48_000, 300, 201);
    let open = pcm_format("S16LE", 48_000);
    for dash in [false, true] {
        let dac = ["S32LE", "S24LE", "S16LE"];
        let (formats, audio) = decoded(&a, &dac, &[48_000], dash, false, Some(&open));
        assert_eq!(formats, ["S24LE@48000"], "dash={dash}");
        assert!(audio == a.pcm, "dash={dash}: samples changed");
    }
}

#[test]
fn a_track_is_resampled_to_join_when_the_dac_lacks_its_rate() {
    let a = clip(16, 96_000, 300, 202);
    let dac = ["S32LE", "S24LE", "S16LE"];
    for (open, joined) in [("S16LE", "S16LE@48000"), ("S24LE", "S24LE@48000")] {
        let open = pcm_format(open, 48_000);
        for dash in [false, true] {
            let (formats, _) = decoded(&a, &dac, &[48_000], dash, false, Some(&open));
            assert_eq!(formats, [joined], "dash={dash}");
        }
    }
}

#[test]
fn a_track_keeps_its_rate_when_the_dac_has_it() {
    let a = clip(16, 96_000, 300, 203);
    let open = pcm_format("S16LE", 48_000);
    for dash in [false, true] {
        let rates = [48_000, 96_000];
        let (formats, audio) = decoded(&a, &["S16LE"], &rates, dash, false, Some(&open));
        assert_eq!(formats, ["S16LE@96000"], "dash={dash}");
        assert!(audio == a.pcm, "dash={dash}: samples changed");
    }
}

#[test]
fn bit_perfect_never_pins() {
    let a = clip(16, 48_000, 300, 204);
    let open = pcm_format("S24LE", 48_000);
    for dash in [false, true] {
        for open in [None, Some(&open)] {
            let dac = ["S32LE", "S24LE", "S16LE"];
            let (formats, audio) = decoded(&a, &dac, &[48_000], dash, true, open);
            assert_eq!(formats, ["S16LE@48000"], "dash={dash} open={open:?}");
            assert!(audio == a.pcm, "dash={dash} open={open:?}");
        }
    }
}

#[test]
fn the_writer_is_told_only_of_formats_that_follow() {
    let open = pcm_format("S24LE", 48_000);
    // Padded to join, resampled to join, resampled on its own.
    for (rate, open) in [(48_000, Some(&open)), (96_000, Some(&open)), (96_000, None)] {
        let a = clip(16, rate, 300, 205);
        for dash in [false, true] {
            let sent = sent_by(&a, &["S24LE", "S16LE"], &[48_000], dash, false, open);
            let audio = sent.iter().find_map(|cmd| match cmd {
                WriterCommand::Data(chunk) => Some(chunk.format.clone()),
                _ => None,
            });
            let hints: Vec<_> = sent
                .iter()
                .filter_map(|cmd| match cmd {
                    WriterCommand::FormatHint(fmt, _) => Some(fmt.clone()),
                    _ => None,
                })
                .collect();
            let audio = audio.expect("it has audio");
            assert!(!hints.is_empty(), "{rate} open={open:?} dash={dash}");
            assert!(
                hints.iter().all(|hint| *hint == audio),
                "{rate} open={open:?} dash={dash}: {hints:?}, then {audio:?}"
            );
        }
    }
}

#[test]
fn waiting_for_the_open_format_ends_when_the_pipeline_is_closed() {
    let fmt = pcm_format("S24LE", 48_000);
    let later = |f: Box<dyn FnOnce() + Send>| {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            f();
        })
    };
    let limit = Duration::from_secs(5);

    let (shared, closing) = (
        DeckShared::new(Box::new(|| {})),
        Arc::new(AtomicBool::new(false)),
    );
    let start = Instant::now();
    later({
        let closing = Arc::clone(&closing);
        Box::new(move || closing.store(true, Ordering::Release))
    });
    assert_eq!(wait_open_fmt(&shared, &closing, limit), None);
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(100), "it did not wait");
    assert!(took < Duration::from_secs(1), "took {took:?}");

    let closing = AtomicBool::new(false);
    let short = Duration::from_millis(50);
    assert_eq!(wait_open_fmt(&shared, &closing, short), None);

    later({
        let (shared, fmt) = (Arc::clone(&shared), fmt.clone());
        Box::new(move || {
            shared.set_open_fmt(Some(&fmt));
        })
    });
    assert_eq!(wait_open_fmt(&shared, &closing, limit), Some(fmt));
}

#[test]
fn a_next_track_waiting_for_the_open_format_can_be_torn_down() {
    let _turn = one_rig_at_a_time();
    let a = clip(16, 48_000, 300, 206);
    for dash in [false, true] {
        let shared = DeckShared::new(Box::new(|| {}));
        let closing = Arc::new(AtomicBool::new(false));
        let next = NextPipeline {
            dac_formats: &["S24LE", "S16LE"],
            dac_rates: &[48_000],
            dash,
            bit_perfect: false,
        };
        let (pipe, rx) = next.build(&a, Some(shared), Arc::clone(&closing));
        pipe.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(rx.is_empty(), "dash={dash}: it did not wait");
        closing.store(true, Ordering::Release);
        within(Duration::from_secs(2), move || {
            pipe.set_state(gst::State::Null).unwrap();
        });
        assert!(rx.is_empty(), "dash={dash}");
    }
}

#[test]
fn a_next_track_ready_before_the_first_is_heard_still_joins_it() {
    let _turn = one_rig_at_a_time();
    let a = clip(16, 48_000, 300, 207);
    for dash in [false, true] {
        let shared = DeckShared::new(Box::new(|| {}));
        let next = NextPipeline {
            dac_formats: &["S24LE", "S16LE"],
            dac_rates: &[48_000],
            dash,
            bit_perfect: false,
        };
        let closing = Arc::new(AtomicBool::new(false));
        let (pipe, rx) = next.build(&a, Some(Arc::clone(&shared)), closing);
        pipe.set_state(gst::State::Playing).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        shared.set_open_fmt(Some(&pcm_format("S24LE", 48_000)));
        run_to_the_end(&pipe);
        let (formats, audio) = audio_of(rx.try_iter());
        assert_eq!(formats, ["S24LE@48000"], "dash={dash}");
        assert!(audio == padded(&a.pcm, 1), "dash={dash}: samples changed");
    }
}

#[test]
fn a_resampled_track_plays_in_exclusive() {
    let rig = Rig::new(&["S16LE"], &[48_000]);
    let a = clip(16, 44_100, 600, 208);
    rig.player.play_url(&a.uri(), None).unwrap();
    // Either way it is over; which of the two it was is checked below.
    let deadline = Instant::now() + Duration::from_secs(10);
    while rig.count("track-finished") + rig.count("audio-error") == 0 {
        assert!(Instant::now() < deadline, "{:?}", rig.events());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(rig.count("audio-error"), 0, "{:?}", rig.events());
    let opens = opens(&rig.dac.log());
    assert!(!opens.is_empty());
    assert!(
        opens.iter().all(|(_, _, rate)| *rate == 48_000),
        "{opens:?}"
    );
}
