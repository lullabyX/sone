use super::rig::*;
use super::{wait_open_fmt, DeckShared};
use crate::audio::dac::sim::{SimDac, Wrote};
use crate::audio::dac::Dac;
use crate::audio::{
    build_appsink_pipeline, configure_alsa_hwparams, AudioCommand, PcmFormat, WriterCommand,
};
use crate::eq::engine::{EqProcessor, EqSlot, EqTarget, SampleFormat};
use crate::eq::filter::{Band, Shape};
use gstreamer as gst;
use gstreamer::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn bit_perfect_sends_a_16_bit_file_untouched() {
    let rig = Rig::new(&["S32LE", "S16LE"], &[44_100, 48_000]).bit_perfect();
    let a = clip(16, 48_000, 600, 1);
    rig.play(&a.uri());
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
    rig.play(&a.uri());
    rig.wait("track-finished");
    let padded: Vec<u8> = a.pcm.chunks(2).flat_map(|s| [0, 0, s[0], s[1]]).collect();
    assert!(find(&written(&rig.dac.log()), &padded).is_some());
}

#[test]
fn a_rate_the_simulated_dac_lacks_is_refused_as_a_real_one_would() {
    let rig = Rig::new(&["S16LE"], &[44_100]).bit_perfect();
    let a = clip(16, 48_000, 300, 4);
    rig.play(&a.uri());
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
fn the_simulated_dac_notes_when_it_ran_dry() {
    let _turn = one_rig_at_a_time();
    let (pcm, sim) = open_dac();
    let noise = clip(16, 48_000, 50, 156).pcm;
    let write = || pcm.io_bytes().writei(&noise).unwrap();
    let play_out = || std::thread::sleep(Duration::from_millis(200));
    let dry = || sim.log().iter().filter(|e| **e == Wrote::RanDry).count();

    play_out();
    write();
    assert_eq!(dry(), 0, "nothing had been played yet");
    play_out();
    assert_eq!(dry(), 0, "nothing was written after it");
    write();
    assert!(matches!(
        &sim.log()[2..],
        [Wrote::RanDry, Wrote::Bytes(bytes)] if *bytes == noise
    ));

    play_out();
    pcm.prepare().unwrap();
    write();
    pcm.drop().unwrap();
    pcm.prepare().unwrap();
    write();
    assert_eq!(dry(), 1, "a prepared DAC starts anew");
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
    rig.play(&a.uri());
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
    // Its last moment lasts half a second: a busy machine can be late.
    let a = clip(16, 48_000, 450, 11);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    wait_for_the_tail(&w, &a.pcm);
    w.paused.store(true, Ordering::Release);
    assert_eq!(w.count("track-finished"), 0, "paused too late");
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
fn a_short_pause_loses_no_audio_on_a_dac_that_cannot_pause() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    let a = clip(16, 48_000, 900, 150);
    let (first, second) = a.pcm.split_at(bytes_in(600));
    w.tx.send(data(first, &fmt, 0)).unwrap();
    w.wait_written(first);
    w.paused.store(true, Ordering::Release);
    w.tx.send(data(second, &fmt, 0)).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    w.paused.store(false, Ordering::Release);
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-finished");
    assert_only_silence_dropped(&w.dac);
    assert!(without_silence(&w.dac) == a.pcm, "audio changed or lost");
}

#[test]
fn a_long_pause_is_over_at_once_on_a_dac_that_cannot_pause() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::new(&["S16LE"], &[48_000], &fmt, true);
    let a = clip(16, 48_000, 900, 151);
    let (first, second) = a.pcm.split_at(bytes_in(600));
    w.tx.send(data(first, &fmt, 0)).unwrap();
    w.wait_written(first);
    let before = w.dac.written_len();
    w.paused.store(true, Ordering::Release);
    w.tx.send(data(second, &fmt, 0)).unwrap();
    // The DAC takes the pause's silence in real time.
    let deadline = Instant::now() + Duration::from_secs(10);
    while w.dac.written_len() < before + bytes_in(1_500) {
        assert!(Instant::now() < deadline, "no silence while paused");
        std::thread::sleep(Duration::from_millis(10));
    }
    w.paused.store(false, Ordering::Release);
    w.wait_written(second);
    assert_only_silence_dropped(&w.dac);
    let log = w.dac.log();
    let cut = log.iter().position(|e| matches!(e, Wrote::Dropped(_)));
    let cut = cut.expect("the silence still queued was played first");
    assert!(
        matches!(&log[cut + 1], Wrote::Bytes(next) if second.starts_with(next)),
        "something came before the audio"
    );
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
        rig.play(&old.uri());
        std::thread::sleep(Duration::from_millis(300));
        let new = clip(16, 48_000, 200, seed);
        rig.play(&new.uri());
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
            None,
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
            Wrote::Dropped(_) | Wrote::RanDry => {}
        }
    }
    opens
}

/// `audio`, written in one piece from byte `start` on, was also heard in one:
/// the DAC never ran dry inside it.
#[track_caller]
fn assert_no_gap(dac: &SimDac, start: usize, audio: &[u8]) {
    let mut at = 0;
    for entry in dac.log() {
        match entry {
            Wrote::Bytes(bytes) => at += bytes.len(),
            Wrote::RanDry => assert!(
                at <= start || at >= start + audio.len(),
                "the DAC ran dry {} bytes into {}",
                at - start,
                audio.len()
            ),
            Wrote::Open { .. } | Wrote::Dropped(_) => {}
        }
    }
}

fn assert_only_silence_dropped(dac: &SimDac) {
    for lost in dropped(dac) {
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
        assert_no_gap(&w.dac, start, &joined);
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

    assert_only_silence_dropped(&w.dac);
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
    assert_only_silence_dropped(&w.dac);
    let opens = opens(&w.dac.log());
    assert_eq!(opens.len(), 1, "reopened for a rate it lacks: {opens:?}");
}

/// Plays 16-bit audio with a 24-bit next track armed, on a DAC whose next
/// `failing` opens fail, until the first is over.
fn end_with_failing_opens(failing: u32, seed: u32) -> WriterRig {
    let (w, fmt) = switching_writer(true);
    let (a, b) = (clip(16, 48_000, 700, seed), clip(24, 48_000, 300, seed + 1));
    let (deck, _) = w.arm(7, 0, 1.0);
    deck.send(data(&b.pcm, &pcm_format("S24LE", 48_000), 0))
        .unwrap();
    w.dac.fail_opens(failing);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-finished");
    std::thread::sleep(Duration::from_millis(300));
    let names: Vec<_> = w.events().into_iter().map(|(name, ..)| name).collect();
    assert_eq!(names, ["track-finished"]);
    assert_only_silence_dropped(&w.dac);
    assert!(find(&written(&w.dac.log()), &a.pcm).is_some());
    w
}

#[test]
fn a_format_the_dac_will_not_open_in_is_followed_by_the_old_one() {
    let w = end_with_failing_opens(1, 152);
    let opens: Vec<_> = opens(&w.dac.log()).into_iter().map(|o| o.1).collect();
    assert_eq!(opens, ["S16LE", "S16LE"]);
}

#[test]
fn a_dac_that_opens_in_neither_format_ends_the_track_normally() {
    let w = end_with_failing_opens(2, 154);
    assert_eq!(opens(&w.dac.log()).len(), 1);
    assert!(
        w.tx.send(WriterCommand::Flush).is_err(),
        "the writer is still there without a device"
    );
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
    assert_only_silence_dropped(&w.dac);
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

/// 16-bit samples as the writer scales them.
fn scaled(pcm: &[u8], by: f32) -> Vec<u8> {
    let samples = pcm.chunks(2).map(|s| i16::from_le_bytes([s[0], s[1]]));
    samples
        .flat_map(|s| ((s as f32 * by).round() as i16).to_le_bytes())
        .collect()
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
fn the_open_format_is_known_while_a_track_has_audio_out_or_one_is_awaited() {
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
    assert_eq!(open_fmt(&w), Some(fmt), "the device is still open in it");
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
            eq_format: None,
        };
        let (pipe, rx) = next.build(&a, Some(shared), Arc::clone(&closing));
        pipe.set_state(gst::State::Playing).unwrap();
        // The wait begins once the stream has a pad.
        let deadline = Instant::now() + Duration::from_secs(10);
        while !pipe.children().iter().any(|e| {
            let decodes = e.factory().is_some_and(|f| f.name() == "uridecodebin");
            decodes && !e.src_pads().is_empty()
        }) {
            assert!(Instant::now() < deadline, "dash={dash}: no pad");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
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
            eq_format: None,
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
    rig.play(&a.uri());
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

// The whole player, from arming the next track to playing it.

const F: &[&str] = &["S32LE", "S24_32LE", "S24LE", "S16LE"];

/// A recording cut in two, and the whole of it. The cut is not on a chunk's edge.
fn split(seed: u32) -> (Clip, Clip, Vec<u8>) {
    let whole = clip(16, 48_000, 2_500, seed).pcm;
    let (a, b) = whole.split_at(bytes_in(1_600) + 7 * 4);
    let part = |pcm: &[u8]| clip_of(16, 48_000, pcm.to_vec());
    (part(a), part(b), whole)
}

fn play(rig: &Rig, clip: &Clip) {
    rig.play(&clip.uri());
}

/// Where `audio` was written in one piece.
#[track_caller]
fn heard(rig: &Rig, audio: &[u8]) -> usize {
    let all = written(&rig.dac.log());
    find(&all, audio).unwrap_or_else(|| {
        panic!(
            "not written in one piece; opens {:?}; events {:?}",
            opens(&rig.dac.log()),
            rig.events()
        )
    })
}

/// Format and rate of every open once `at` bytes had been written.
fn opens_after(rig: &Rig, at: usize) -> Vec<(String, u32)> {
    let opens = opens(&rig.dac.log()).into_iter();
    opens
        .filter(|(before, ..)| *before > at)
        .map(|(_, format, rate)| (format, rate))
        .collect()
}

/// Waits for the end and checks that `joins` tracks followed the first.
#[track_caller]
fn assert_ends_after(rig: &Rig, joins: usize) {
    rig.wait("track-finished");
    std::thread::sleep(Duration::from_millis(200));
    let counts = ["track-advanced", "track-finished", "audio-error"].map(|e| rig.count(e));
    assert_eq!(counts, [joins, 1, 0], "{:?}", rig.events());
}

/// Nothing followed `a`, which was played to its end.
#[track_caller]
fn assert_only_the_first_plays(rig: &Rig, a: &Clip, b: &Clip) {
    assert_ends_after(rig, 0);
    heard(rig, &a.pcm);
    assert!(find(&written(&rig.dac.log()), &b.pcm).is_none());
    assert_only_silence_dropped(&rig.dac);
}

/// Plays `a`, then `b`, and checks that the device was opened again in this
/// format between them and that nothing of either was lost.
#[track_caller]
fn assert_reopens(rig: &Rig, a: &Clip, b: &Clip, format: &str, rate: u32) {
    play(rig, a);
    rig.arm(b, 2);
    assert_ends_after(rig, 1);
    let start = heard(rig, &a.pcm);
    assert_eq!(opens_after(rig, start), [(format.to_string(), rate)]);
    assert!(heard(rig, &b.pcm) >= start + a.pcm.len());
    assert_only_silence_dropped(&rig.dac);
}

/// Plays `a`, then `b`, and checks that `sent` went out in one piece with the
/// device left as it was.
#[track_caller]
fn assert_joins(rig: &Rig, a: &Clip, b: &Clip, sent: &[u8]) {
    play(rig, a);
    rig.arm(b, 2);
    assert_ends_after(rig, 1);
    let start = heard(rig, sent);
    assert_eq!(opens_after(rig, start), []);
}

fn a_recording_split_in_two_arrives_whole(rig: Rig, seed: u32) {
    let (a, b, whole) = split(seed);
    play(&rig, &a);
    rig.arm(&b, 2);
    let advanced = rig.wait("track-advanced");
    assert_eq!(advanced["trackId"], 2);
    assert_eq!(advanced["qid"], "2");
    assert_ends_after(&rig, 1);
    assert_no_gap(&rig.dac, heard(&rig, &whole), &whole);
    let opens = opens(&rig.dac.log());
    let real: Vec<_> = opens.iter().filter(|(_, f, _)| f == "S16LE").collect();
    assert_eq!(real.len(), 1, "{opens:?}");
    assert!(opens.len() <= 2, "{opens:?}");
}

#[test]
fn a_recording_split_in_two_arrives_whole_in_bit_perfect() {
    a_recording_split_in_two_arrives_whole(Rig::new(F, &[48_000]).bit_perfect(), 300);
}

#[test]
fn a_recording_split_in_two_arrives_whole_in_exclusive() {
    a_recording_split_in_two_arrives_whole(Rig::new(F, &[48_000]), 301);
}

/// Mono 16-bit noise, and the same as stereo with both channels alike.
fn mono(millis: u32, seed: u32) -> (Clip, Vec<u8>) {
    let noise = clip(16, 48_000, millis, seed).pcm;
    let pcm: Vec<u8> = noise.chunks(4).flat_map(|f| [f[0], f[1]]).collect();
    let both = pcm.chunks(2).flat_map(|s| [s[0], s[1], s[0], s[1]]).collect();
    (clip_shaped(1, 16, 48_000, pcm), both)
}

#[test]
fn a_mono_file_goes_out_on_both_channels_untouched() {
    for bit_perfect in [false, true] {
        let rig = Rig::new(&["S16LE"], &[48_000]);
        let rig = if bit_perfect { rig.bit_perfect() } else { rig };
        let (a, both) = mono(400, 310);
        play(&rig, &a);
        assert_ends_after(&rig, 0);
        heard(&rig, &both);
    }
}

#[test]
fn a_mono_file_joins_a_stereo_one() {
    for bit_perfect in [false, true] {
        let rig = Rig::new(&["S16LE"], &[48_000]);
        let rig = if bit_perfect { rig.bit_perfect() } else { rig };
        let a = clip(16, 48_000, 1_200, 311);
        let (b, both) = mono(400, 312);
        play(&rig, &a);
        rig.arm(&b, 2);
        assert_ends_after(&rig, 1);
        let start = heard(&rig, &a.pcm);
        assert_eq!(opens_after(&rig, start), []);
        assert!(heard(&rig, &both) >= start + a.pcm.len());
    }
}

/// Outside bit-perfect the converter may dither an 8-bit file's last bit.
#[test]
fn an_8_bit_file_is_padded_to_16_bit() {
    for bit_perfect in [false, true] {
        let rig = Rig::new(&["S16LE"], &[48_000]);
        let rig = if bit_perfect { rig.bit_perfect() } else { rig };
        let noise = clip(16, 48_000, 400, 313).pcm;
        let pcm: Vec<u8> = noise.chunks(2).map(|s| s[0]).collect();
        let padded: Vec<u8> = pcm.iter().flat_map(|u| [0, u ^ 0x80]).collect();
        play(&rig, &clip_shaped(2, 8, 48_000, pcm));
        assert_ends_after(&rig, 0);
        if bit_perfect {
            heard(&rig, &padded);
            continue;
        }
        let samples = |bytes: &[u8]| -> Vec<i32> {
            let pairs = bytes.chunks_exact(2);
            pairs.map(|s| i32::from(i16::from_le_bytes([s[0], s[1]]))).collect()
        };
        let (out, want) = (samples(&written(&rig.dac.log())), samples(&padded));
        let close = |at: usize| want.iter().zip(&out[at..]).all(|(w, o)| (w - o).abs() <= 1);
        assert!(
            (0..=out.len() - want.len()).any(close),
            "more than the last bit changed"
        );
    }
}

#[test]
fn a_surround_file_plays_as_stereo() {
    for bit_perfect in [false, true] {
        let rig = Rig::new(&["S16LE"], &[48_000]);
        let rig = if bit_perfect { rig.bit_perfect() } else { rig };
        let frames = 48_000 * 400 / 1000;
        let noise = clip(16, 48_000, 1_200, 314).pcm;
        let a = clip_shaped(6, 16, 48_000, noise[..frames * 12].to_vec());
        play(&rig, &a);
        assert_ends_after(&rig, 0);
        let out = written(&rig.dac.log());
        let heard: Vec<_> = out.chunks(4).filter(|f| f.iter().any(|b| *b != 0)).collect();
        assert!(heard.len().abs_diff(frames) < 64, "{} frames", heard.len());
        assert!(rig.dac.log().iter().all(|w| !matches!(w, Wrote::Open { channels, .. } if *channels != 2)));
    }
}

#[test]
fn files_of_every_shape_play_through_the_equalizer() {
    let frames = 48_000 * 400 / 1000;
    let noise = clip(16, 48_000, 1_200, 315).pcm;
    let shapes = [
        clip_shaped(1, 16, 48_000, noise[..frames * 2].to_vec()),
        clip_shaped(6, 16, 48_000, noise[..frames * 12].to_vec()),
        clip_shaped(2, 8, 48_000, noise[..frames * 2].to_vec()),
        clip_float(48_000, 400, 316),
    ];
    for a in shapes {
        let rig = Rig::new(F, &[48_000]);
        rig.equalize();
        play(&rig, &a);
        assert_ends_after(&rig, 0);
        let out = written(&rig.dac.log());
        let heard = out.chunks(8).filter(|f| f.iter().any(|b| *b != 0)).count();
        assert!(heard.abs_diff(frames) < 64, "{heard} frames");
    }
}

#[test]
fn a_file_and_a_stream_never_join() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b, _) = split(303);
    play(&rig, &a);
    rig.arm_with(&b.data_uri(), 2, 1.0, false);
    rig.wait("track-finished");
    assert_eq!(rig.count("track-advanced"), 0);
}

#[test]
fn a_stream_and_a_file_never_join() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b, _) = split(305);
    rig.play(&a.data_uri());
    rig.wait_written(&a.pcm[..bytes_in(100)]);
    rig.arm(&b, 2);
    rig.wait("track-finished");
    assert_eq!(rig.count("track-advanced"), 0);
}

#[test]
fn a_file_of_any_shape_follows_a_stereo_one() {
    let frames = 48_000 * 400 / 1000;
    let noise = clip(16, 48_000, 1_200, 317).pcm;
    let shapes = [
        clip_shaped(6, 16, 48_000, noise[..frames * 12].to_vec()),
        clip_shaped(2, 8, 48_000, noise[..frames * 2].to_vec()),
        clip_float(48_000, 400, 318),
        clip(24, 96_000, 400, 319),
    ];
    for bit_perfect in [false, true] {
        for b in &shapes {
            let rig = Rig::new(F, &[48_000, 96_000]);
            let rig = if bit_perfect { rig.bit_perfect() } else { rig };
            let a = clip(16, 48_000, 1_200, 320);
            play(&rig, &a);
            rig.arm(b, 2);
            assert_eq!(rig.wait("track-advanced")["trackId"], 2);
            assert_ends_after(&rig, 1);
            heard(&rig, &a.pcm);
        }
    }
}

#[test]
fn a_stream_is_followed_by_a_stream() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b, _) = split(304);
    rig.play(&a.data_uri());
    rig.wait_written(&a.pcm[..bytes_in(100)]);
    rig.arm_with(&b.data_uri(), 2, 1.0, false);
    assert_eq!(rig.wait("track-advanced")["trackId"], 2);
}

#[test]
fn three_tracks_join_one_after_another() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let whole = clip(16, 48_000, 3_900, 302).pcm;
    let part = |from, to| clip_of(16, 48_000, whole[bytes_in(from)..bytes_in(to)].to_vec());
    let (a, b, c) = (part(0, 1_500), part(1_500, 3_000), part(3_000, 3_900));
    play(&rig, &a);
    rig.arm(&b, 2);
    assert_eq!(rig.wait("track-advanced")["trackId"], 2);
    rig.arm(&c, 3);
    assert_eq!(rig.wait("track-advanced")["trackId"], 3);
    assert_ends_after(&rig, 2);
    assert_no_gap(&rig.dac, heard(&rig, &whole), &whole);
}

#[test]
fn bit_perfect_reopens_for_a_24_bit_track_after_a_16_bit_one() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 303), clip(24, 48_000, 500, 304));
    assert_reopens(&rig, &a, &b, "S24LE", 48_000);
}

#[test]
fn bit_perfect_reopens_for_a_16_bit_track_after_a_24_bit_one() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(24, 48_000, 1_600, 305), clip(16, 48_000, 500, 306));
    assert_reopens(&rig, &a, &b, "S16LE", 48_000);
}

#[test]
fn exclusive_reopens_for_a_24_bit_track_after_a_16_bit_one() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b) = (clip(16, 48_000, 1_600, 307), clip(24, 48_000, 500, 308));
    assert_reopens(&rig, &a, &b, "S24LE", 48_000);
}

#[test]
fn exclusive_reopens_for_a_rate_change_the_dac_can_follow() {
    let rig = Rig::new(F, &[48_000, 96_000]);
    let (a, b) = (clip(16, 48_000, 1_600, 309), clip(16, 96_000, 500, 310));
    assert_reopens(&rig, &a, &b, "S16LE", 96_000);
}

#[test]
fn a_rate_change_reopens() {
    let rig = Rig::new(F, &[48_000, 96_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 311), clip(16, 96_000, 500, 312));
    assert_reopens(&rig, &a, &b, "S16LE", 96_000);
}

#[test]
fn exclusive_pads_a_16_bit_track_after_a_24_bit_one() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b) = (clip(24, 48_000, 1_600, 313), clip(16, 48_000, 500, 314));
    let sent = [a.pcm.as_slice(), &padded(&b.pcm, 1)].concat();
    assert_joins(&rig, &a, &b, &sent);
}

/// 24-bit samples as the top bytes of 32-bit ones.
fn padded_24(pcm: &[u8]) -> Vec<u8> {
    pcm.chunks(3).flat_map(|s| [0, s[0], s[1], s[2]]).collect()
}

#[test]
fn exclusive_joins_16_and_24_bit_on_a_dac_that_only_takes_32_bit() {
    let rig = Rig::new(&["S32LE"], &[48_000]);
    let (a, b) = (clip(24, 48_000, 1_600, 315), clip(16, 48_000, 500, 316));
    let sent = [padded_24(&a.pcm), padded(&b.pcm, 2)].concat();
    assert_joins(&rig, &a, &b, &sent);
}

#[test]
fn a_dac_that_only_takes_32_bit_joins_16_and_24_bit() {
    let rig = Rig::new(&["S32LE"], &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 317), clip(24, 48_000, 500, 318));
    let sent = [padded(&a.pcm, 2), padded_24(&b.pcm)].concat();
    assert_joins(&rig, &a, &b, &sent);
}

#[test]
fn a_lossless_track_after_a_float_one() {
    for bit_perfect in [false, true] {
        let mut rig = Rig::new(&["S32LE", "S16LE"], &[48_000]);
        if bit_perfect {
            rig = rig.bit_perfect();
        }
        let (a, b) = (clip_float(48_000, 1_600, 319), clip(16, 48_000, 500, 320));
        play(&rig, &a);
        rig.arm(&b, 2);
        assert_ends_after(&rig, 1);
        if bit_perfect {
            heard(&rig, &b.pcm);
            assert_eq!(opens_after(&rig, 0), [("S16LE".to_string(), 48_000)]);
            assert_only_silence_dropped(&rig.dac);
        } else {
            let start = heard(&rig, &padded(&b.pcm, 2));
            assert_eq!(opens_after(&rig, 0), []);
            let before = &written(&rig.dac.log())[start - 8..start];
            assert_ne!(before, [0; 8], "silence went between the tracks");
        }
    }
}

#[test]
fn bit_perfect_refuses_a_rate_the_dac_lacks_when_its_turn_comes() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 321), clip(16, 96_000, 500, 322));
    play(&rig, &a);
    rig.arm(&b, 2);
    assert_only_the_first_plays(&rig, &a, &b);
    let opens = opens(&rig.dac.log());
    let in_its_format = opens.iter().filter(|(_, f, _)| f == "S16LE").count();
    assert_eq!(in_its_format, 1, "{opens:?}");
    assert_eq!(opens.last().unwrap().1, "S16LE", "{opens:?}");
    rig.player.stop().unwrap();
    play(&rig, &b);
    let error = rig.wait("audio-error");
    assert_eq!(error["message"]["message"]["code"], "audio.rateUnsupported");
}

#[test]
fn exclusive_resamples_the_next_track_to_join() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b) = (clip(16, 48_000, 1_600, 323), clip(16, 96_000, 500, 324));
    assert_joins(&rig, &a, &b, &a.pcm);
    assert_eq!(rig.count("audio-resampled"), 1);
    let all = written(&rig.dac.log());
    let next = &all[heard(&rig, &a.pcm) + a.pcm.len()..][..bytes_in(50)];
    assert!(
        next.iter().filter(|b| **b != 0).count() > next.len() / 2,
        "silence went between the tracks"
    );
}

#[test]
fn the_next_tracks_normalization_starts_on_its_first_sample() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b, _) = split(325);
    play(&rig, &a);
    rig.arm_with(&b.uri(), 2, 0.5, false);
    rig.wait("track-advanced");
    // Works out the volume anew, from the gain the worker holds.
    rig.player.set_volume(1.0).unwrap();
    assert_ends_after(&rig, 1);
    heard(&rig, &[a.pcm.clone(), scaled(&b.pcm, 0.5)].concat());
}

#[test]
fn bit_perfect_ignores_a_gain_on_the_next_track() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, whole) = split(326);
    play(&rig, &a);
    rig.arm_with(&b.uri(), 2, 0.5, false);
    assert_ends_after(&rig, 1);
    heard(&rig, &whole);
}

#[test]
fn the_volume_in_force_carries_over_the_join() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b, whole) = split(327);
    rig.player.set_volume(0.5).unwrap();
    play(&rig, &a);
    rig.arm_with(&b.uri(), 2, 1.0, false);
    assert_ends_after(&rig, 1);
    heard(&rig, &scaled(&whole, 0.125));
}

#[test]
fn gapless_off_does_not_join() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, _) = split(328);
    rig.player.set_gapless(false).unwrap();
    play(&rig, &a);
    rig.arm(&b, 2);
    assert_only_the_first_plays(&rig, &a, &b);
}

#[test]
fn gapless_turned_off_after_arming_does_not_join() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, _) = split(329);
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.player.set_gapless(false).unwrap();
    assert_only_the_first_plays(&rig, &a, &b);
}

/// The next track is dropped by `change`, and one armed after it does not join
/// a writer that `change` has made the wrong one. Played after the first, it
/// goes to the DAC `change` returns, untouched. `then` runs once it is over.
fn a_change_is_respected_at_the_next_track(
    seed: u32,
    change: impl Fn(&Rig) -> Arc<SimDac>,
    then: impl Fn(&Rig),
) {
    for arm_again in [false, true] {
        let rig = Rig::new(F, &[48_000]);
        let (a, b, _) = split(seed);
        play(&rig, &a);
        rig.arm(&b, 2);
        let next_dac = change(&rig);
        if arm_again {
            rig.arm(&b, 2);
        }
        assert_only_the_first_plays(&rig, &a, &b);

        rig.player.stop().unwrap();
        play(&rig, &b);
        rig.wait("track-finished");
        assert_eq!(rig.count("audio-error"), 0, "{:?}", rig.events());
        let log = next_dac.log();
        assert!(find(&written(&log), &b.pcm).is_some());
        let last = opens(&log).pop().unwrap();
        assert_eq!((last.1.as_str(), last.2), ("S16LE", 48_000));
        if !Arc::ptr_eq(&next_dac, &rig.dac) {
            assert_never_sent(&rig, &b);
        }
        then(&rig);
    }
}

#[test]
fn a_changed_device_is_respected_at_the_next_track() {
    let change = |rig: &Rig| {
        let (other, dac) = sim_device(F, &[48_000]);
        rig.player.set_exclusive_mode(true, Some(other)).unwrap();
        dac
    };
    a_change_is_respected_at_the_next_track(330, change, |_| {});
}

#[test]
fn a_changed_mode_is_respected_at_the_next_track() {
    let change = |rig: &Rig| {
        rig.player.set_bit_perfect(true).unwrap();
        Arc::clone(&rig.dac)
    };
    // Exclusive would resample it.
    let refuses_a_rate = |rig: &Rig| {
        rig.player.stop().unwrap();
        play(rig, &clip(16, 96_000, 300, 157));
        let error = rig.wait("audio-error");
        assert_eq!(error["message"]["message"]["code"], "audio.rateUnsupported");
    };
    a_change_is_respected_at_the_next_track(331, change, refuses_a_rate);
}

#[test]
fn saving_the_proxy_settings_drops_the_next_track() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, _) = split(340);
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.player
        .set_proxy_settings(crate::ProxySettings::default());
    assert_only_the_first_plays(&rig, &a, &b);
}

#[test]
fn clearing_the_next_track_ends_the_first_normally() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, _) = split(332);
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.player.clear_next_track().unwrap();
    assert_only_the_first_plays(&rig, &a, &b);
}

#[test]
fn a_replaced_next_track_is_the_one_that_plays() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, c, whole) = split(333);
    let b = clip(16, 48_000, 500, 334);
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.arm(&c, 3);
    assert_eq!(rig.wait("track-advanced")["trackId"], 3);
    assert_ends_after(&rig, 1);
    heard(&rig, &whole);
    assert!(find(&written(&rig.dac.log()), &b.pcm).is_none());
}

#[test]
fn the_same_track_armed_again_keeps_its_place_and_takes_the_new_qid() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, whole) = split(335);
    play(&rig, &a);
    rig.arm(&b, 2);
    let (gain, none) = (1.0, f64::NAN);
    rig.player
        .set_next_track(b.uri(), gain, 2, "q9".into(), none, none, false)
        .unwrap();
    let advanced = rig.wait("track-advanced");
    assert_eq!(
        (&advanced["trackId"], &advanced["qid"]),
        (&2.into(), &"q9".into())
    );
    assert_ends_after(&rig, 1);
    heard(&rig, &whole);
}

#[test]
fn the_same_track_armed_again_is_not_rebuilt_and_takes_the_new_gain() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b, _) = split(342);
    play(&rig, &a);
    rig.arm_with(&b.uri(), 2, 1.0, false);
    // An address that can't be played: built anew, nothing would follow.
    let (gone, none) = ("file:///nonexistent.wav", f64::NAN);
    rig.player
        .set_next_track(gone.into(), 0.5, 2, "q9".into(), none, none, false)
        .unwrap();
    assert_eq!(rig.wait("track-advanced")["qid"], "q9");
    assert_ends_after(&rig, 1);
    heard(&rig, &[a.pcm.clone(), scaled(&b.pcm, 0.5)].concat());
}

#[test]
fn a_clicked_track_keeps_its_own_level_right_after_a_join() {
    // A click sends the track's gain, then the track; the join may fall between.
    for gain_before_the_join in [false, true] {
        let rig = Rig::new(F, &[48_000]);
        let a = clip(16, 48_000, 1_600, 343);
        let (b, c) = (clip(16, 48_000, 1_500, 344), clip(16, 48_000, 500, 345));
        play(&rig, &a);
        rig.arm_with(&b.uri(), 2, 0.5, false);
        if gain_before_the_join {
            rig.player.set_normalization_gain(0.25).unwrap();
            rig.wait("track-advanced");
        } else {
            rig.wait("track-advanced");
            rig.player.set_normalization_gain(0.25).unwrap();
        }
        play(&rig, &c);
        assert_ends_after(&rig, 1);
        let all = written(&rig.dac.log());
        assert!(
            find(&all, &scaled(&c.pcm, 0.25)).is_some(),
            "gain_before_the_join={gain_before_the_join}: at the level of the joined track: {}",
            find(&all, &scaled(&c.pcm, 0.5)).is_some()
        );
    }
}

/// A named pipe standing in for a stream that is slow to arrive, held open so
/// that opening it to read does not block.
fn slow_stream(dir: &tempfile::TempDir) -> (std::fs::File, String) {
    let path = dir.path().join("slow");
    let name = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let mut both_ends = std::fs::OpenOptions::new();
    let pipe = both_ends.read(true).write(true).open(&path).unwrap();
    (pipe, format!("file://{}", path.display()))
}

#[test]
fn a_track_that_took_over_before_it_had_audio_gets_its_signal_path() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 346), clip(24, 48_000, 500, 347));
    let dir = tempfile::tempdir().unwrap();
    let (mut pipe, uri) = slow_stream(&dir);
    play(&rig, &a);
    rig.arm_with(&uri, 2, 1.0, false);
    rig.wait("track-advanced");
    // Any command: the worker looks when it has something to do.
    let formats = || {
        rig.player.get_position().unwrap();
        [
            rig.player.snapshot_decoded_caps(),
            rig.player.snapshot_output_caps(),
        ]
        .map(|caps| caps.map(|c| c.format))
    };
    assert_eq!(formats(), [None, None], "the first track's");

    let wav = std::fs::read(b.uri().strip_prefix("file://").unwrap()).unwrap();
    std::thread::spawn(move || std::io::Write::write_all(&mut pipe, &wav));
    assert_ends_after(&rig, 1);
    heard(&rig, &b.pcm);
    assert_eq!(formats(), [Some("S24LE".into()), Some("S24LE".into())]);
    rig.player.stop().unwrap();
    assert_eq!(formats(), [None, None], "nothing plays");
}

#[test]
fn position_restarts_with_the_next_track() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, _) = split(336);
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.wait("track-advanced");
    let position = rig.player.get_position().unwrap();
    assert!(position < 0.6, "{position}");
}

#[test]
fn a_seek_in_the_track_that_took_over_works() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 337), clip(16, 48_000, 1_500, 338));
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.wait("track-advanced");
    rig.player.seek(0.1).unwrap();
    assert_ends_after(&rig, 1);
    let end = heard(&rig, &b.pcm[bytes_in(100)..]) + bytes_in(1_400);
    // Or what was waiting before the seek was played first.
    assert!(
        written(&rig.dac.log())[end..].iter().all(|b| *b == 0),
        "it was played twice"
    );
}

#[test]
fn the_end_of_the_track_that_took_over_is_known_after_a_seek_in_the_first() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, _) = split(341);
    play(&rig, &a);
    rig.arm(&b, 2);
    // A seek needs a started pipeline. It leaves the first track's clock ahead
    // of the armed one's.
    std::thread::sleep(Duration::from_millis(400));
    rig.player.seek(0.1).unwrap();
    assert_ends_after(&rig, 1);
    heard(&rig, &[&a.pcm[bytes_in(100)..], &b.pcm].concat());
    assert!(rig.player.is_finished().unwrap());
}

#[test]
fn a_next_track_that_fails_is_only_dropped() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b, _) = split(339);
    // One fails as it starts, the other on its bus: it is no audio at all.
    let text = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(text.path(), "not a sound\n".repeat(1_000)).unwrap();
    let text = format!("file://{}", text.path().display());
    play(&rig, &a);
    rig.arm_with("file:///nonexistent.wav", 2, 1.0, false);
    rig.arm_with(&text, 3, 1.0, false);
    assert_only_the_first_plays(&rig, &a, &b);
}

#[test]
fn a_next_track_that_took_over_before_it_had_audio_starts_as_soon_as_it_loads() {
    let (w, fmt) = switching_writer(false);
    let (a, b) = (clip(16, 48_000, 300, 209), clip(16, 48_000, 300, 210));
    let (deck, _) = w.arm(7, 0, 1.0);
    w.tx.send(data(&a.pcm, &fmt, 0)).unwrap();
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-advanced");

    // Its stream starts only now.
    let next = NextPipeline {
        dac_formats: &["S32LE", "S24LE", "S16LE"],
        dac_rates: &[48_000, 96_000],
        dash: false,
        bit_perfect: false,
        eq_format: None,
    };
    let closing = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    assert_eq!(
        wait_open_fmt(&w.shared, &closing, Duration::from_secs(5)),
        Some(fmt)
    );
    let (pipe, rx) = next.build(&b, Some(Arc::clone(&w.shared)), closing);
    std::thread::spawn(move || rx.iter().try_for_each(|cmd| deck.send(cmd)));
    pipe.set_state(gst::State::Playing).unwrap();
    w.wait_written(&b.pcm);
    let took = start.elapsed();
    pipe.set_state(gst::State::Null).unwrap();
    assert!(took < Duration::from_secs(2), "took {took:?}");
    assert_eq!(opens(&w.dac.log()).len(), 1);
}

#[test]
fn a_24_bit_track_joins_a_float_format_without_losing_a_bit() {
    let a = clip(24, 48_000, 300, 211);
    let open = pcm_format("F32LE", 48_000);
    let samples: Vec<f32> = a
        .pcm
        .chunks(3)
        .map(|s| (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0)
        .collect();
    // As left by an AAC track; on its own the 24-bit one goes out as S32LE.
    for dash in [false, true] {
        let dac = ["S32LE", "F32LE", "S16LE"];
        let (formats, audio) = decoded(&a, &dac, &[48_000], dash, false, Some(&open));
        assert_eq!(formats, ["F32LE@48000"], "dash={dash}");
        let sent: Vec<f32> = audio
            .chunks(4)
            .map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
            .collect();
        assert!(sent == samples, "dash={dash}: samples changed");
    }
}

// Everything a user can do, or a next track can do wrong, around a join.

/// Not even the start of `clip` was sent to the DAC.
#[track_caller]
fn assert_never_sent(rig: &Rig, clip: &Clip) {
    let sent = find(&written(&rig.dac.log()), &clip.pcm[..bytes_in(5)]);
    assert_eq!(sent, None, "{:?}", rig.events());
}

/// What was written, without the 16-bit stereo frames that are silence: a clip
/// has none.
fn without_silence(dac: &SimDac) -> Vec<u8> {
    let all = written(&dac.log());
    let frames = all.chunks(4).filter(|frame| *frame != [0; 4]);
    frames.collect::<Vec<_>>().concat()
}

/// How many bytes the DAC had accepted when the next track was announced.
fn advanced_at(rig: &Rig) -> usize {
    let events = rig.events();
    let advanced = events.iter().find(|(name, ..)| name == "track-advanced");
    advanced.expect("a next track took over").2
}

#[test]
fn a_missing_next_track_does_not_disturb_the_one_playing() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let a = clip(16, 48_000, 1_600, 400);
    play(&rig, &a);
    rig.arm_with("file:///nonexistent.wav", 2, 1.0, false);
    assert_ends_after(&rig, 0);
    heard(&rig, &a.pcm);
    assert_only_silence_dropped(&rig.dac);
}

#[test]
fn a_refused_next_track_does_not_disturb_the_one_playing() {
    let rig = Rig::new(&["S24_32LE", "S16LE"], &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 401), clip(32, 48_000, 500, 402));
    play(&rig, &a);
    rig.arm(&b, 2);
    assert_ends_after(&rig, 0);
    heard(&rig, &a.pcm);
    assert_only_silence_dropped(&rig.dac);
    assert!(
        without_silence(&rig.dac) == a.pcm,
        "some of the refused track"
    );
}

/// Sends `bytes` down the pipe and hangs up, as a stream that arrives at last.
fn deliver(mut pipe: std::fs::File, bytes: Vec<u8>) {
    std::thread::spawn(move || std::io::Write::write_all(&mut pipe, &bytes));
}

#[test]
fn a_slow_next_track_takes_over_after_the_first_and_plays_when_it_arrives() {
    for bit_perfect in [false, true] {
        let mut rig = Rig::new(F, &[48_000]);
        if bit_perfect {
            rig = rig.bit_perfect();
        }
        let (a, b) = (clip(16, 48_000, 1_600, 403), clip(16, 48_000, 500, 404));
        let dir = tempfile::tempdir().unwrap();
        let (pipe, uri) = slow_stream(&dir);
        play(&rig, &a);
        rig.arm_with(&uri, 2, 1.0, false);
        rig.wait("track-advanced");
        assert_eq!(rig.count("track-finished"), 0);

        let arrived = rig.dac.written_len();
        deliver(
            pipe,
            std::fs::read(b.uri().strip_prefix("file://").unwrap()).unwrap(),
        );
        assert_ends_after(&rig, 1);
        let a_end = heard(&rig, &a.pcm) + a.pcm.len();
        assert!(advanced_at(&rig) >= a_end, "bit_perfect={bit_perfect}");
        // The DAC takes silence in real time until then.
        let waited = heard(&rig, &b.pcm) - arrived;
        assert!(
            waited < bytes_in(1_000),
            "bit_perfect={bit_perfect}: {waited} bytes of silence after it arrived"
        );
        assert_only_silence_dropped(&rig.dac);
    }
}

#[test]
fn an_error_in_the_track_that_took_over_is_reported_for_it_at_position_0() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let a = clip(16, 48_000, 1_600, 405);
    let dir = tempfile::tempdir().unwrap();
    let (pipe, uri) = slow_stream(&dir);
    play(&rig, &a);
    rig.arm_with(&uri, 2, 1.0, false);
    rig.wait("track-advanced");
    deliver(pipe, b"not a sound\n".repeat(1_000));
    let error = rig.wait("audio-error");
    assert_eq!(error["position"], 0.0, "{error}");
    std::thread::sleep(Duration::from_secs(1));
    let names: Vec<_> = rig.events().into_iter().map(|(name, ..)| name).collect();
    assert_eq!(names, ["track-advanced", "audio-error"]);
    heard(&rig, &a.pcm);
    assert_only_silence_dropped(&rig.dac);
}

#[test]
fn stop_at_the_join_stops() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 406), clip(16, 48_000, 1_500, 407));
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.wait("track-advanced");
    rig.player.stop().unwrap();
    assert!(rig.player.is_finished().unwrap());
    let sent = rig.dac.written_len();
    // Longer than what was left of the track.
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(rig.events().len(), 1, "{:?}", rig.events());
    assert_eq!(rig.dac.written_len(), sent, "it played on");
    assert!(rig.player.is_finished().unwrap());
}

#[test]
fn stop_just_before_the_join_stops() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_800, 408), clip(16, 48_000, 500, 409));
    play(&rig, &a);
    rig.arm(&b, 2);
    std::thread::sleep(Duration::from_millis(900));
    rig.player.stop().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(rig.events(), []);
    assert_never_sent(&rig, &b);
}

#[test]
fn a_seek_back_before_the_end_keeps_the_next_track_for_later() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 2_500, 410), clip(16, 48_000, 500, 411));
    play(&rig, &a);
    rig.arm(&b, 2);
    std::thread::sleep(Duration::from_millis(1_000));
    rig.player.seek(0.2).unwrap();
    assert_eq!(rig.count("track-advanced"), 0);
    assert_ends_after(&rig, 1);
    let rest = &a.pcm[bytes_in(200)..];
    let start = heard(&rig, &[rest, &b.pcm].concat());
    let before_the_seek = heard(&rig, &a.pcm[..bytes_in(1_000)]);
    assert!(
        start >= before_the_seek + bytes_in(1_000),
        "it was not played again"
    );
    assert_eq!(advanced_at(&rig), start + rest.len());
}

#[test]
fn a_pause_before_the_end_holds_the_join() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_800, 412), clip(16, 48_000, 500, 413));
    play(&rig, &a);
    rig.arm(&b, 2);
    std::thread::sleep(Duration::from_millis(900));
    rig.player.pause().unwrap();
    std::thread::sleep(Duration::from_millis(1_000));
    assert_eq!(rig.count("track-advanced"), 0);
    assert_never_sent(&rig, &b);
    rig.player.resume().unwrap();
    assert_ends_after(&rig, 1);
    assert!(without_silence(&rig.dac) == [a.pcm.as_slice(), &b.pcm].concat());
}

#[test]
fn pause_and_resume_after_a_join() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 414), clip(16, 48_000, 1_500, 415));
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.wait("track-advanced");
    rig.player.pause().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    rig.player.resume().unwrap();
    assert_ends_after(&rig, 1);
    assert!(without_silence(&rig.dac) == [a.pcm.as_slice(), &b.pcm].concat());
    assert_only_silence_dropped(&rig.dac);
}

#[test]
fn a_click_on_another_track_drops_the_prepared_one() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 416), clip(16, 48_000, 500, 417));
    let c = clip(16, 48_000, 1_000, 418);
    play(&rig, &a);
    rig.arm(&b, 2);
    play(&rig, &c);
    assert_ends_after(&rig, 0);
    heard(&rig, &c.pcm);
    assert_never_sent(&rig, &b);
}

#[test]
fn a_click_right_after_a_join_plays_the_clicked_track() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_600, 419), clip(16, 48_000, 1_500, 420));
    let c = clip(16, 48_000, 1_000, 421);
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.wait("track-advanced");
    play(&rig, &c);
    assert_ends_after(&rig, 1);
    let end = heard(&rig, &c.pcm) + c.pcm.len();
    let after = &written(&rig.dac.log())[end..];
    assert!(after.iter().all(|b| *b == 0), "the joined track came back");
}

#[test]
fn the_same_track_twice_in_a_row_joins_with_itself() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let a = clip(16, 48_000, 1_600, 422);
    assert_joins(&rig, &a, &a, &a.pcm.repeat(2));
}

#[test]
fn a_track_shorter_than_the_buffer_joins_and_ends() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 1_500, 423), clip(16, 48_000, 400, 424));
    let c = clip(16, 48_000, 1_500, 425);
    play(&rig, &a);
    rig.arm(&b, 2);
    assert_eq!(rig.wait("track-advanced")["trackId"], 2);
    rig.arm(&c, 3);
    assert_eq!(rig.wait("track-advanced")["trackId"], 3);
    assert_ends_after(&rig, 2);
    heard(&rig, &[a.pcm.as_slice(), &b.pcm, &c.pcm].concat());
}

#[test]
fn a_track_armed_after_the_end_is_not_played() {
    let rig = Rig::new(F, &[48_000]).bit_perfect();
    let (a, b) = (clip(16, 48_000, 600, 426), clip(16, 48_000, 500, 427));
    play(&rig, &a);
    rig.wait("track-finished");
    let (gain, none) = (1.0, f64::NAN);
    rig.player
        .set_next_track(b.uri(), gain, 2, "2".into(), none, none, false)
        .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    rig.player.stop().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(rig.events().len(), 1, "{:?}", rig.events());
    assert_never_sent(&rig, &b);
}

#[test]
fn the_open_format_is_known_after_two_tracks_without_audio() {
    let (w, fmt) = switching_writer(false);
    let (_deck, _) = w.arm(7, 0, 1.0);
    assert_eq!(open_fmt(&w), None);
    w.tx.send(end_of_track(0)).unwrap();
    w.wait("track-advanced");
    assert_eq!(open_fmt(&w), Some(fmt));
}

#[test]
fn a_started_track_shows_its_normalization_gain() {
    let rig = Rig::new(F, &[48_000]);
    let a = clip(16, 48_000, 1_600, 600);
    rig.player.set_normalization_gain(0.5).unwrap();
    play(&rig, &a);
    assert_eq!(rig.path.snapshot().norm_gain_factor, 0.5);
}

#[test]
fn a_padded_track_shows_what_it_was_decoded_to() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b) = (clip(24, 48_000, 1_600, 601), clip(16, 48_000, 1_500, 602));
    play(&rig, &a);
    rig.arm(&b, 2);
    rig.wait("track-advanced");
    let path = rig.path.snapshot();
    assert_eq!(path.decoded_format.as_deref(), Some("S16LE"));
    assert_eq!(path.output_format.as_deref(), Some("S24LE"));
}

// The equalizer and a join.

fn eq_slot() -> Arc<EqSlot> {
    let slot = EqSlot::new();
    slot.set(EqTarget {
        bands: vec![Band {
            shape: Shape::Peak,
            freq: 80.0,
            gain: -9.0,
            q: 1.0,
        }],
        hold: false,
    });
    slot
}

/// What one equalizer makes of `chunks`, played one after another.
fn equalized(slot: &Arc<EqSlot>, fmt: &PcmFormat, chunks: &[&[u8]]) -> Vec<u8> {
    let mut eq = EqProcessor::new(Arc::clone(slot), true);
    let sample = SampleFormat::from_gst(&fmt.gst_format);
    eq.set_format(sample, fmt.sample_rate, fmt.channels);
    let mut out = Vec::new();
    for chunk in chunks {
        let mut chunk = chunk.to_vec();
        assert!(eq.process(&mut chunk, 1.0));
        out.extend(chunk);
    }
    out
}

fn silence_reports(w: &WriterRig) -> Vec<u64> {
    let told = w.worker.try_iter();
    told.filter_map(|cmd| match cmd {
        AudioCommand::WriterSilent { generation } => Some(generation),
        _ => None,
    })
    .collect()
}

#[test]
fn the_equalizer_carries_on_over_a_join() {
    let fmt = pcm_format("S16LE", 48_000);
    let slot = eq_slot();
    let formats = ["S32LE", "S24LE", "S16LE"];
    let w = WriterRig::with_eq(&formats, &[48_000], &fmt, false, Some(Arc::clone(&slot)));
    let (a, b) = (clip(16, 48_000, 700, 400), clip(16, 48_000, 300, 401));
    // The next track's clock is behind the playing one's, as after a seek.
    let (deck, _) = w.arm(7, 3, 1.0);
    deck.send(data(&b.pcm, &fmt, 3)).unwrap();
    deck.send(end_of_track(3)).unwrap();
    w.tx.send(data(&a.pcm, &fmt, 9)).unwrap();
    w.tx.send(end_of_track(9)).unwrap();
    w.wait("track-finished");

    let one = equalized(&slot, &fmt, &[&a.pcm, &b.pcm]);
    let restarted = [
        equalized(&slot, &fmt, &[&a.pcm]),
        equalized(&slot, &fmt, &[&b.pcm]),
    ]
    .concat();
    assert!(one != restarted, "these clips can't tell the two apart");
    let all = written(&w.dac.log());
    assert!(
        find(&all, &one).is_some(),
        "the filters started over at the join: {}",
        if find(&all, &restarted).is_some() { "yes" } else { "something else was written" }
    );
    assert_eq!(
        silence_reports(&w),
        [3],
        "one report, from the track that ended in silence"
    );
}

#[test]
fn a_track_that_ends_without_a_next_one_reports_the_silence() {
    let fmt = pcm_format("S16LE", 48_000);
    let w = WriterRig::with_eq(&["S16LE"], &[48_000], &fmt, false, Some(eq_slot()));
    let a = clip(16, 48_000, 300, 402);
    w.tx.send(data(&a.pcm, &fmt, 4)).unwrap();
    assert_eq!(silence_reports(&w), [0u64; 0], "told while it still played");
    w.tx.send(end_of_track(4)).unwrap();
    w.wait("track-finished");
    assert_eq!(silence_reports(&w), [4]);
}

/// The format a next track is sent in when the device is open in `open`.
fn next_format(open: &str, eq_format: Option<&str>, dash: bool) -> Vec<String> {
    let _turn = one_rig_at_a_time();
    let shared = DeckShared::new(Box::new(|| {}));
    shared.set_open_fmt(Some(&pcm_format(open, 48_000)));
    let next = NextPipeline {
        dac_formats: &["S32LE", "S24LE", "S16LE"],
        dac_rates: &[48_000],
        dash,
        bit_perfect: false,
        eq_format,
    };
    let a = clip(16, 48_000, 300, 403);
    audio_of(sent_through(&next, &a, Some(shared)).into_iter()).0
}

#[test]
fn with_the_equalizer_on_a_16_bit_track_does_not_join_in_16_bit() {
    for dash in [false, true] {
        // Without it the track joins in the open format.
        assert_eq!(next_format("S16LE", None, dash), ["S16LE@48000"], "dash={dash}");
        assert_eq!(next_format("S32LE", None, dash), ["S32LE@48000"], "dash={dash}");
        // With it the track needs the equalizer's format: the device reopens.
        assert_eq!(next_format("S16LE", Some("S32LE"), dash), ["S32LE@48000"], "dash={dash}");
        assert_eq!(next_format("S32LE", Some("S32LE"), dash), ["S32LE@48000"], "dash={dash}");
        assert_eq!(next_format("S24LE", Some("S32LE"), dash), ["S32LE@48000"], "dash={dash}");
    }
}

#[test]
fn two_16_bit_tracks_join_in_the_equalizers_format() {
    let rig = Rig::new(F, &[48_000]);
    rig.equalize();
    let (a, b) = (clip(16, 48_000, 1_600, 404), clip(16, 48_000, 500, 405));
    play(&rig, &a);
    rig.arm(&b, 2);
    assert_ends_after(&rig, 1);

    let log = rig.dac.log();
    let all = written(&log);
    let plain = [padded(&a.pcm, 2), padded(&b.pcm, 2)].concat();
    assert!(find(&all, &plain).is_none(), "the equalizer changed nothing");
    let first_audio = all.iter().position(|b| *b != 0).expect("silence only");
    let open: Vec<_> = opens(&log)
        .into_iter()
        .filter(|(before, ..)| *before <= first_audio)
        .map(|(_, format, _)| format)
        .collect();
    assert_eq!(open.last().map(String::as_str), Some("S32LE"), "{open:?}");
    assert_eq!(opens_after(&rig, first_audio), [], "the device reopened");
    let sounding = all.len() - first_audio - all.iter().rev().position(|b| *b != 0).unwrap();
    assert!(
        sounding >= plain.len(),
        "{sounding} bytes of sound for {} of audio",
        plain.len()
    );
    assert_no_gap(&rig.dac, first_audio, &all[first_audio..first_audio + plain.len()]);
    assert_only_silence_dropped(&rig.dac);
}

#[test]
fn a_track_armed_after_the_equalizer_is_switched_on_reopens_the_device_wide() {
    let rig = Rig::new(F, &[48_000]);
    let (a, b) = (clip(16, 48_000, 1_600, 406), clip(16, 48_000, 500, 407));
    play(&rig, &a);
    rig.wait_written(&a.pcm[..bytes_in(200)]);
    rig.equalize();
    rig.arm(&b, 2);
    assert_ends_after(&rig, 1);

    let log = rig.dac.log();
    let all = written(&log);
    let a_start = find(&all, &a.pcm[..bytes_in(200)]).unwrap();
    let after = opens_after(&rig, a_start);
    assert_eq!(after, [("S32LE".to_string(), 48_000)], "{:?}", opens(&log));
    assert!(find(&all, &padded(&b.pcm, 2)).is_none(), "the next track was not equalized");
    assert_only_silence_dropped(&rig.dac);
}

/// A writer with the equalizer on whose 16-bit track has ended while the
/// next one, of generation 3, had no audio yet.
fn late_next_track(a: &Clip) -> (WriterRig, PcmFormat, Arc<EqSlot>, crossbeam_channel::Sender<WriterCommand>) {
    let fmt = pcm_format("S16LE", 48_000);
    let slot = eq_slot();
    let w = WriterRig::with_eq(&["S16LE"], &[48_000], &fmt, false, Some(Arc::clone(&slot)));
    let (deck, _) = w.arm(7, 3, 1.0);
    // Before the writer runs: it skips a slot that is being read elsewhere.
    let played = equalized(&slot, &fmt, &[&a.pcm]);
    w.tx.send(data(&a.pcm, &fmt, 9)).unwrap();
    w.tx.send(end_of_track(9)).unwrap();
    wait_for_the_tail(&w, &played);
    (w, fmt, slot, deck)
}

#[test]
fn the_equalizer_starts_over_for_a_track_that_follows_silence() {
    let (a, b) = (clip(16, 48_000, 300, 410), clip(16, 48_000, 300, 411));
    let (w, fmt, slot, deck) = late_next_track(&a);
    deck.send(data(&b.pcm, &fmt, 3)).unwrap();
    deck.send(end_of_track(3)).unwrap();
    w.wait("track-finished");
    let all = written(&w.dac.log());
    // The same equalizer, started over between the two.
    let mut eq = EqProcessor::new(Arc::clone(&slot), true);
    eq.set_format(SampleFormat::from_gst("S16LE"), 48_000, 2);
    let (mut first, mut second) = (a.pcm.clone(), b.pcm.clone());
    eq.process(&mut first, 1.0);
    eq.reset();
    eq.process(&mut second, 1.0);
    assert!(second != equalized(&slot, &fmt, &[&a.pcm, &b.pcm])[a.pcm.len()..]);
    assert!(
        find(&all, &second).is_some(),
        "the first track still rang in the second"
    );
}

#[test]
fn a_writer_that_ends_before_a_late_track_has_audio_reports_that_track() {
    let (w, _, _, _deck) = late_next_track(&clip(16, 48_000, 300, 412));
    w.wait("track-advanced");
    w.tx.send(WriterCommand::Shutdown).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut told = Vec::new();
    while told.is_empty() && Instant::now() < deadline {
        told = silence_reports(&w);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(told, [3]);
}
