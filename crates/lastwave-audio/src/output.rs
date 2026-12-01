use cpal::traits::{DeviceTrait, HostTrait};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcmFormat {
    pub sample_rate_hz: u32,
    pub bit_depth: u16,
    pub channels: u16,
}

impl PcmFormat {
    pub fn label(&self) -> String {
        format!(
            "{:.1} kHz · {}-bit · {}ch",
            self.sample_rate_hz as f32 / 1000.0,
            self.bit_depth,
            self.channels
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DacDevice {
    pub id: String,
    pub name: String,
    pub host_name: String,
    pub is_default: bool,
    pub exclusive_supported: bool,
    pub formats: Vec<PcmFormat>,
}

impl DacDevice {
    pub fn supports(&self, fmt: PcmFormat) -> bool {
        self.formats.contains(&fmt)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BitPerfectReason {
    BitPerfectActive,
    DeviceUnavailable,
    PeqActive,
    LoudnessActive,
    AutoMixActive,
    DspActive,
    CrossfadeActive,
    SpeedNotUnity,
    SharedMode,
    ExclusiveUnavailable,
    FormatUnsupported,
    Resampling,
    FormatConversion,
}

impl BitPerfectReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::BitPerfectActive => "Bit-Perfect Direct Path",
            Self::DeviceUnavailable => "Output device unavailable",
            Self::PeqActive => "Bypassed: Parametric EQ active",
            Self::LoudnessActive => "Bypassed: Normalization active",
            Self::AutoMixActive => "Bypassed: Automix active",
            Self::DspActive => "Bypassed: Headphone DSP active",
            Self::CrossfadeActive => "Bypassed: Crossfade active",
            Self::SpeedNotUnity => "Bypassed: Playback speed != 1.0x",
            Self::SharedMode => "Shared mixer mode (PipeWire / Pulse / ALSA dmix)",
            Self::ExclusiveUnavailable => "Exclusive hardware mode unavailable",
            Self::FormatUnsupported => "No compatible hardware PCM format",
            Self::Resampling => "Software sample-rate conversion active",
            Self::FormatConversion => "Bit-depth conversion active",
        }
    }

    pub fn is_bit_perfect(self) -> bool {
        self == Self::BitPerfectActive
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormatDecision {
    pub source: PcmFormat,
    pub output: Option<PcmFormat>,
    pub native_match: bool,
    pub resampling: bool,
    pub format_conversion: bool,
    pub note: String,
}

pub struct FormatNegotiator;

impl FormatNegotiator {
    pub fn negotiate(
        source: PcmFormat,
        device: Option<&DacDevice>,
        exclusive_requested: bool,
    ) -> FormatDecision {
        let Some(device) = device else {
            return FormatDecision {
                source,
                output: if exclusive_requested { None } else { Some(source) },
                native_match: false,
                resampling: exclusive_requested,
                format_conversion: exclusive_requested,
                note: if exclusive_requested {
                    "No output device selected".into()
                } else {
                    "Shared mode — Linux audio daemon may resample".into()
                },
            };
        };

        if !exclusive_requested {
            return FormatDecision {
                source,
                output: Some(source),
                native_match: false,
                resampling: true,
                format_conversion: true,
                note: format!("{} Shared — mixer in signal path", device.host_name),
            };
        }

        if !device.exclusive_supported || device.formats.is_empty() {
            return FormatDecision {
                source,
                output: None,
                native_match: false,
                resampling: true,
                format_conversion: true,
                note: format!("Exclusive mode unavailable on {}", device.name),
            };
        }

        if device.supports(source) {
            return FormatDecision {
                source,
                output: Some(source),
                native_match: true,
                resampling: false,
                format_conversion: false,
                note: format!("DAC supports {}", source.label()),
            };
        }

        if let Some(pick) = device
            .formats
            .iter()
            .filter(|f| f.sample_rate_hz == source.sample_rate_hz && f.channels == source.channels)
            .max_by_key(|f| f.bit_depth)
            .copied()
        {
            return FormatDecision {
                source,
                output: Some(pick),
                native_match: false,
                resampling: false,
                format_conversion: pick.bit_depth != source.bit_depth,
                note: format!("Native bit depth unavailable — using {}", pick.label()),
            };
        }

        let pick = device.formats.first().copied();
        FormatDecision {
            source,
            output: pick,
            native_match: false,
            resampling: pick.map(|p| p.sample_rate_hz != source.sample_rate_hz).unwrap_or(true),
            format_conversion: pick.map(|p| p.bit_depth != source.bit_depth).unwrap_or(true),
            note: pick
                .map(|p| format!("Negotiated fallback {}", p.label()))
                .unwrap_or_else(|| "No compatible PCM format".into()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn evaluate(
        decision: &FormatDecision,
        exclusive_requested: bool,
        exclusive_active: bool,
        device_available: bool,
        dsp_active: bool,
        peq_active: bool,
        crossfade: bool,
        speed: f32,
        loudness: bool,
        auto_mix: bool,
    ) -> BitPerfectReason {
        if !device_available {
            return BitPerfectReason::DeviceUnavailable;
        }
        if peq_active {
            return BitPerfectReason::PeqActive;
        }
        if loudness {
            return BitPerfectReason::LoudnessActive;
        }
        if auto_mix {
            return BitPerfectReason::AutoMixActive;
        }
        if dsp_active {
            return BitPerfectReason::DspActive;
        }
        if crossfade {
            return BitPerfectReason::CrossfadeActive;
        }
        if (speed - 1.0).abs() > 0.001 {
            return BitPerfectReason::SpeedNotUnity;
        }
        if !exclusive_requested || !exclusive_active {
            return if exclusive_requested {
                BitPerfectReason::ExclusiveUnavailable
            } else {
                BitPerfectReason::SharedMode
            };
        }
        if decision.output.is_none() {
            return BitPerfectReason::FormatUnsupported;
        }
        if decision.resampling {
            return BitPerfectReason::Resampling;
        }
        if decision.format_conversion || !decision.native_match {
            return BitPerfectReason::FormatConversion;
        }
        BitPerfectReason::BitPerfectActive
    }
}

pub fn enumerate_output_devices() -> Vec<DacDevice> {
    let host = cpal::default_host();
    let host_name = format!("{:?}", host.id());
    let default_name = host
        .default_output_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();

    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for dev in devices {
        let Ok(name) = dev.name() else {
            continue;
        };
        let mut formats = Vec::new();
        if let Ok(configs) = dev.supported_output_configs() {
            for cfg in configs {
                let bits = match cfg.sample_format() {
                    cpal::SampleFormat::I16 | cpal::SampleFormat::U16 => 16,
                    cpal::SampleFormat::I32 | cpal::SampleFormat::F32 => 32,
                    _ => 24,
                };
                for &rate in &[44_100_u32, 48_000, 88_200, 96_000, 176_400, 192_000] {
                    if rate >= cfg.min_sample_rate().0 && rate <= cfg.max_sample_rate().0 {
                        formats.push(PcmFormat {
                            sample_rate_hz: rate,
                            bit_depth: bits,
                            channels: cfg.channels(),
                        });
                    }
                }
            }
        }
        let is_hw = name.starts_with("hw:") || name.starts_with("plughw:") || name.contains("USB");
        out.push(DacDevice {
            id: name.clone(),
            is_default: name == default_name,
            name,
            host_name: host_name.clone(),
            exclusive_supported: is_hw || !formats.is_empty(),
            formats,
        });
    }
    out
}
