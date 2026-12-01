use biquad::{Biquad, Coefficients, DirectForm2Transposed, Q_BUTTERWORTH_F32, ToHertz, Type};

pub const EQ_BAND_FREQS_HZ: [u32; 10] = [31, 63, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
pub const EQ_MAX_GAIN_DB: f32 = 8.0;

pub fn eq_band_label(hz: u32) -> String {
    if hz >= 1000 {
        format!("{}k", hz / 1000)
    } else {
        hz.to_string()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EqPreset {
    pub name: &'static str,
    pub gains_db: [f32; 10],
}

pub struct EqualizerPresets;

impl EqualizerPresets {
    pub const CUSTOM_NAME: &'static str = "Custom";

    pub const FLAT: EqPreset = EqPreset {
        name: "Default",
        gains_db: [0.0; 10],
    };
    pub const STUDIO_MASTER: EqPreset = EqPreset {
        name: "Studio Master",
        gains_db: [2.7, 2.2, 0.6, -2.6, -0.6, 1.2, 3.0, 4.0, 4.3, 4.8],
    };
    pub const VOCAL_CLARITY: EqPreset = EqPreset {
        name: "Vocal Clarity",
        gains_db: [-1.2, -0.5, 0.0, 1.0, 2.5, 3.5, 2.8, 2.0, 1.5, 1.0],
    };
    pub const DEEP_BASS_CLEAN: EqPreset = EqPreset {
        name: "Deep Bass Clean",
        gains_db: [4.8, 3.5, 2.5, 0.0, -0.5, 0.0, 0.0, 0.0, 0.5, 0.5],
    };
    pub const BASS_BOOST: EqPreset = EqPreset {
        name: "Bass Boost",
        gains_db: [6.0, 5.0, 3.5, 1.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    };
    pub const WARM: EqPreset = EqPreset {
        name: "Warm",
        gains_db: [2.0, 2.0, 1.5, 1.0, 0.5, 0.0, -0.5, -1.2, -2.0, -2.8],
    };
    pub const BRIGHT: EqPreset = EqPreset {
        name: "Bright",
        gains_db: [-1.0, -0.5, 0.0, 0.0, 0.0, 0.5, 1.5, 3.0, 4.0, 4.5],
    };
    pub const LATE_NIGHT: EqPreset = EqPreset {
        name: "Late Night",
        gains_db: [1.5, 1.0, 0.5, 0.0, 0.0, 0.5, 1.0, 1.0, 0.5, 0.0],
    };
    pub const ROCK: EqPreset = EqPreset {
        name: "Rock",
        gains_db: [3.8, 3.0, 1.5, -1.0, -0.8, 0.5, 2.0, 3.0, 3.8, 4.0],
    };
    pub const POP: EqPreset = EqPreset {
        name: "Pop",
        gains_db: [-0.8, 0.0, 1.0, 2.0, 1.8, 1.0, 0.5, 1.0, 1.8, 2.5],
    };
    pub const ELECTRONIC: EqPreset = EqPreset {
        name: "Electronic",
        gains_db: [4.2, 3.0, 2.0, -0.5, 0.5, 2.0, 2.5, 2.5, 3.2, 4.0],
    };
    pub const RNB: EqPreset = EqPreset {
        name: "R&B",
        gains_db: [4.8, 3.5, 2.0, -0.5, -0.8, 0.5, 1.8, 2.5, 3.0, 3.0],
    };
    pub const ACOUSTIC: EqPreset = EqPreset {
        name: "Acoustic",
        gains_db: [2.8, 2.0, 1.5, 1.0, 1.8, 2.0, 1.2, 1.0, 1.2, 1.5],
    };
    pub const CLASSICAL: EqPreset = EqPreset {
        name: "Classical",
        gains_db: [2.8, 2.0, 1.5, 0.0, 0.0, 0.5, 1.8, 2.0, 2.8, 3.0],
    };
    pub const JAZZ: EqPreset = EqPreset {
        name: "Jazz",
        gains_db: [2.2, 1.5, 1.0, -0.5, 0.2, 1.0, 1.8, 2.0, 2.5, 2.5],
    };
    pub const TREBLE_AIR: EqPreset = EqPreset {
        name: "Treble Air",
        gains_db: [0.0, 0.0, -0.5, -0.5, 0.2, 1.0, 1.8, 3.0, 4.0, 5.0],
    };
    pub const SPEECH: EqPreset = EqPreset {
        name: "Speech / Podcast",
        gains_db: [-4.0, -3.0, -1.5, 0.0, 1.5, 3.0, 3.5, 2.5, 0.5, -1.0],
    };

    pub const ALL: &'static [EqPreset] = &[
        Self::FLAT,
        Self::STUDIO_MASTER,
        Self::VOCAL_CLARITY,
        Self::DEEP_BASS_CLEAN,
        Self::BASS_BOOST,
        Self::WARM,
        Self::BRIGHT,
        Self::LATE_NIGHT,
        Self::ROCK,
        Self::POP,
        Self::ELECTRONIC,
        Self::RNB,
        Self::ACOUSTIC,
        Self::CLASSICAL,
        Self::JAZZ,
        Self::TREBLE_AIR,
        Self::SPEECH,
    ];

    pub fn by_name(name: &str) -> Option<EqPreset> {
        Self::ALL
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .copied()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HeadphoneBand {
    pub hz: f32,
    pub q: f32,
    pub gain_db: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct HeadphoneProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub preamp_db: f32,
    pub bands: &'static [HeadphoneBand],
}

impl HeadphoneProfile {
    pub fn is_off(&self) -> bool {
        self.id == "off" || self.bands.is_empty()
    }
}

pub struct HeadphoneProfiles;

impl HeadphoneProfiles {
    pub const OFF: HeadphoneProfile = HeadphoneProfile {
        id: "off",
        name: "Off",
        description: "No headphone correction.",
        preamp_db: 0.0,
        bands: &[],
    };

    pub const WH1000XM5: HeadphoneProfile = HeadphoneProfile {
        id: "sony-wh-1000xm5",
        name: "Sony WH-1000XM5",
        description: "Less sub-bass, a little more presence.",
        preamp_db: -1.0,
        bands: &[
            HeadphoneBand { hz: 45.0, q: 0.70, gain_db: -4.0 },
            HeadphoneBand { hz: 180.0, q: 0.90, gain_db: -1.5 },
            HeadphoneBand { hz: 2800.0, q: 1.20, gain_db: 2.5 },
            HeadphoneBand { hz: 6500.0, q: 2.00, gain_db: 1.0 },
        ],
    };

    pub const QC_ULTRA: HeadphoneProfile = HeadphoneProfile {
        id: "bose-qc-ultra",
        name: "Bose QC Ultra",
        description: "Tames the bass shelf and the upper treble.",
        preamp_db: -1.0,
        bands: &[
            HeadphoneBand { hz: 55.0, q: 0.70, gain_db: -3.5 },
            HeadphoneBand { hz: 300.0, q: 1.00, gain_db: -1.0 },
            HeadphoneBand { hz: 3200.0, q: 1.00, gain_db: 2.0 },
            HeadphoneBand { hz: 8500.0, q: 2.00, gain_db: -2.0 },
        ],
    };

    pub const AIRPODS_MAX: HeadphoneProfile = HeadphoneProfile {
        id: "airpods-max",
        name: "AirPods Max",
        description: "Light bass cut and a softer 8 kHz region.",
        preamp_db: -1.0,
        bands: &[
            HeadphoneBand { hz: 50.0, q: 0.80, gain_db: -2.5 },
            HeadphoneBand { hz: 250.0, q: 1.00, gain_db: -1.0 },
            HeadphoneBand { hz: 3000.0, q: 1.20, gain_db: 1.5 },
            HeadphoneBand { hz: 7500.0, q: 2.50, gain_db: -2.5 },
        ],
    };

    pub const HD600: HeadphoneProfile = HeadphoneProfile {
        id: "sennheiser-hd600",
        name: "Sennheiser HD 600",
        description: "Bass lift and a cut on the 6 kHz peak.",
        preamp_db: -5.5,
        bands: &[
            HeadphoneBand { hz: 105.0, q: 0.70, gain_db: 5.5 },
            HeadphoneBand { hz: 200.0, q: 0.80, gain_db: -2.0 },
            HeadphoneBand { hz: 5800.0, q: 3.00, gain_db: -3.0 },
            HeadphoneBand { hz: 10000.0, q: 0.70, gain_db: -1.5 },
        ],
    };

    pub const M50X: HeadphoneProfile = HeadphoneProfile {
        id: "ath-m50x",
        name: "Audio-Technica ATH-M50x",
        description: "Pulls back the V-shaped bass and treble.",
        preamp_db: -1.0,
        bands: &[
            HeadphoneBand { hz: 60.0, q: 0.70, gain_db: -4.5 },
            HeadphoneBand { hz: 300.0, q: 1.00, gain_db: 2.0 },
            HeadphoneBand { hz: 4000.0, q: 1.50, gain_db: -2.0 },
            HeadphoneBand { hz: 10000.0, q: 2.00, gain_db: -3.5 },
        ],
    };

    pub const DT770: HeadphoneProfile = HeadphoneProfile {
        id: "dt-770",
        name: "Beyerdynamic DT 770",
        description: "Cuts the bass shelf and the 8 kHz spike.",
        preamp_db: -1.0,
        bands: &[
            HeadphoneBand { hz: 55.0, q: 0.70, gain_db: -3.0 },
            HeadphoneBand { hz: 250.0, q: 1.00, gain_db: 1.0 },
            HeadphoneBand { hz: 7800.0, q: 3.50, gain_db: -5.0 },
            HeadphoneBand { hz: 12000.0, q: 1.50, gain_db: -1.5 },
        ],
    };

    pub const ALL: &'static [HeadphoneProfile] = &[
        Self::OFF,
        Self::WH1000XM5,
        Self::QC_ULTRA,
        Self::AIRPODS_MAX,
        Self::HD600,
        Self::M50X,
        Self::DT770,
    ];

    pub fn by_id(id: &str) -> HeadphoneProfile {
        let key = id.trim().to_lowercase();
        Self::ALL
            .iter()
            .find(|p| p.id == key)
            .copied()
            .unwrap_or(Self::OFF)
    }
}

/// Real-time stereo biquad parametric EQ + AutoEQ headphone correction DSP chain.
pub struct BiquadEqChain {
    sample_rate: f32,
    channels: usize,
    preamp_linear: f32,
    filters_per_channel: Vec<Vec<DirectForm2Transposed<f32>>>,
}

impl BiquadEqChain {
    pub fn new(
        sample_rate: u32,
        channels: usize,
        eq_enabled: bool,
        eq_gains_db: &[f32; 10],
        headphone_profile_id: &str,
    ) -> Self {
        let sr = (sample_rate.max(8000)) as f32;
        let ch = channels.max(1);
        let hp = HeadphoneProfiles::by_id(headphone_profile_id);

        let mut bands: Vec<(f32, f32, f32)> = Vec::new();
        let mut max_boost: f32 = 0.0;

        if eq_enabled {
            for (idx, &hz) in EQ_BAND_FREQS_HZ.iter().enumerate() {
                let g = eq_gains_db[idx].clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB);
                if g.abs() > 0.05 && (hz as f32) < sr * 0.45 {
                    bands.push((hz as f32, 1.41, g));
                    if g > max_boost {
                        max_boost = g;
                    }
                }
            }
        }

        let mut preamp_db = if max_boost > 0.0 { -max_boost * 0.5 } else { 0.0 };
        if !hp.is_off() {
            preamp_db += hp.preamp_db;
            for b in hp.bands {
                if b.hz < sr * 0.45 {
                    bands.push((b.hz, b.q.max(0.1), b.gain_db));
                }
            }
        }

        let mut filters_per_channel: Vec<Vec<DirectForm2Transposed<f32>>> =
            (0..ch).map(|_| Vec::with_capacity(bands.len())).collect();
        for &(hz, q, gain_db) in &bands {
            if let Ok(coeffs) = Coefficients::<f32>::from_params(
                Type::PeakingEQ(gain_db),
                sr.hz(),
                hz.hz(),
                q.max(Q_BUTTERWORTH_F32 * 0.5),
            ) {
                for ch_filters in &mut filters_per_channel {
                    ch_filters.push(DirectForm2Transposed::<f32>::new(coeffs));
                }
            }
        }

        let preamp_linear = 10.0_f32.powf(preamp_db / 20.0);
        Self {
            sample_rate: sr,
            channels: ch,
            preamp_linear,
            filters_per_channel,
        }
    }

    pub fn is_passthrough(&self) -> bool {
        self.filters_per_channel
            .first()
            .map(|f| f.is_empty())
            .unwrap_or(true)
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn process_interleaved(&mut self, samples: &mut [f32]) {
        if self.is_passthrough() {
            return;
        }
        let ch = self.channels;
        let preamp = self.preamp_linear;
        if ch == 2 {
            let (left_slice, right_slice) = self.filters_per_channel.split_at_mut(1);
            let filters_l = &mut left_slice[0];
            let filters_r = &mut right_slice[0];
            for frame in samples.chunks_exact_mut(2) {
                let mut xl = frame[0] * preamp;
                for filter in filters_l.iter_mut() {
                    xl = filter.run(xl);
                }
                frame[0] = soft_clip(xl);

                let mut xr = frame[1] * preamp;
                for filter in filters_r.iter_mut() {
                    xr = filter.run(xr);
                }
                frame[1] = soft_clip(xr);
            }
            return;
        }
        for frame in samples.chunks_mut(ch) {
            for (c, sample) in frame.iter_mut().enumerate() {
                let mut x = *sample * preamp;
                for filter in &mut self.filters_per_channel[c] {
                    x = filter.run(x);
                }
                *sample = soft_clip(x);
            }
        }
    }
}

/// C1-continuous soft-knee limiter above ±0.92 so inter-sample peaks never hit a hard step.
#[inline]
fn soft_clip(x: f32) -> f32 {
    const THRESHOLD: f32 = 0.92;
    const HEADROOM: f32 = 1.0 - THRESHOLD;
    let abs = x.abs();
    if abs <= THRESHOLD {
        x
    } else {
        let excess = (abs - THRESHOLD) / HEADROOM;
        x.signum() * (THRESHOLD + HEADROOM * excess.tanh())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_chain_modifies_signal_when_enabled() {
        let mut chain = BiquadEqChain::new(
            48000,
            2,
            true,
            &EqualizerPresets::STUDIO_MASTER.gains_db,
            "sennheiser-hd600",
        );
        assert!(!chain.is_passthrough());
        let mut buf = vec![0.25_f32; 512];
        chain.process_interleaved(&mut buf);
        assert!(buf.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }

    #[test]
    fn soft_clip_is_continuous_and_bounded() {
        assert_eq!(soft_clip(0.92), 0.92);
        let just_above = soft_clip(0.9201);
        assert!((just_above - 0.9201).abs() < 1e-4, "step discontinuity: {just_above}");
        assert!(soft_clip(1.0) > 0.98 && soft_clip(1.0) < 1.0);
        assert!(soft_clip(3.5) <= 1.0 && soft_clip(3.5) > 0.99);
        assert!(soft_clip(-3.5) >= -1.0 && soft_clip(-3.5) < -0.99);
    }
}
