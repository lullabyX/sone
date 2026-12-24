//! The device the exclusive writer plays to. It forwards to `alsa::PCM`; in
//! tests a device named `sim:<key>` adds a simulated DAC on top.
//!
//! `&Dac` coerces to `&alsa::PCM`, whose own `io_bytes`, `delay`, `drop`,
//! `prepare` and `pause` know nothing of the simulated DAC: code that uses
//! those takes `&Dac`.

use super::PcmFormat;

#[cfg(test)]
pub(in crate::audio) mod sim;

pub(super) struct Dac {
    pcm: alsa::PCM,
    #[cfg(test)]
    sim: Option<sim::Attached>,
}

impl std::ops::Deref for Dac {
    type Target = alsa::PCM;

    fn deref(&self) -> &alsa::PCM {
        &self.pcm
    }
}

impl Dac {
    /// Opens `device` for playback, in blocking mode.
    pub(super) fn open(device: &str) -> alsa::Result<Dac> {
        #[cfg(test)]
        if let Some(key) = device.strip_prefix("sim:") {
            let sim = Some(sim::Attached::to(key)?);
            let pcm = alsa::PCM::new("null", alsa::Direction::Playback, false)?;
            return Ok(Dac { pcm, sim });
        }
        Ok(Dac {
            pcm: alsa::PCM::new(device, alsa::Direction::Playback, false)?,
            #[cfg(test)]
            sim: None,
        })
    }

    pub(super) fn io_bytes(&self) -> DacIo<'_> {
        DacIo {
            io: self.pcm.io_bytes(),
            #[cfg(test)]
            sim: self.sim.as_ref(),
        }
    }

    /// Whether it is playing, as opposed to still filling before its start.
    pub(super) fn is_running(&self) -> bool {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            return sim.is_running();
        }
        self.pcm.state() == alsa::pcm::State::Running
    }

    /// Whether `pause` can freeze it now: not every device can.
    pub(super) fn can_pause(&self) -> bool {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            return sim.can_pause();
        }
        self.is_running() && self.pcm.hw_params_current().is_ok_and(|p| p.can_pause())
    }

    pub(super) fn pause(&self, pause: bool) -> alsa::Result<()> {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            return sim.pause(pause);
        }
        self.pcm.pause(pause)
    }

    pub(super) fn delay(&self) -> alsa::Result<alsa::pcm::Frames> {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            return Ok(sim.delay());
        }
        self.pcm.delay()
    }

    pub(super) fn drop(&self) -> alsa::Result<()> {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            sim.cut();
        }
        self.pcm.drop()
    }

    pub(super) fn prepare(&self) -> alsa::Result<()> {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            sim.prepare();
        }
        self.pcm.prepare()
    }

    /// What the device takes. A real device already answered through ALSA; a
    /// simulated one has limits ALSA's null device lacks.
    pub(super) fn limit_formats(&self, probed: Vec<&'static str>) -> Vec<&'static str> {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            return sim.limit_formats(probed);
        }
        probed
    }

    pub(super) fn limit_rates(&self, probed: Vec<u32>) -> Vec<u32> {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            return sim.limit_rates(probed);
        }
        probed
    }

    /// Refuses a rate a simulated device lacks, with the error a real one
    /// gives from `set_rate`.
    #[cfg_attr(not(test), allow(unused_variables))]
    pub(super) fn accepts(&self, fmt: &PcmFormat, bit_perfect: bool) -> Result<(), String> {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            return sim.accepts(fmt.sample_rate, bit_perfect);
        }
        Ok(())
    }

    /// Called once hw params are committed, with the negotiated format.
    #[cfg_attr(not(test), allow(unused_variables))]
    pub(super) fn configured(&self, fmt: &PcmFormat) {
        #[cfg(test)]
        if let Some(sim) = &self.sim {
            let buffer = self
                .pcm
                .hw_params_current()
                .and_then(|p| p.get_buffer_size())
                .expect("hw params are committed");
            sim.configured(fmt, buffer as usize);
        }
    }
}

pub(super) struct DacIo<'a> {
    io: alsa::pcm::IO<'a, u8>,
    #[cfg(test)]
    sim: Option<&'a sim::Attached>,
}

impl DacIo<'_> {
    /// Returns the frames written.
    pub(super) fn writei(&self, buf: &[u8]) -> alsa::Result<usize> {
        #[cfg(test)]
        if let Some(sim) = self.sim {
            return sim.write(buf);
        }
        self.io.writei(buf)
    }
}
