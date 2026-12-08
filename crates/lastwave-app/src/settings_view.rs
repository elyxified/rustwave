use iced::widget::{
    Column, Row, Space, button, column, container, horizontal_space, image as iced_image,
    mouse_area, pick_list, row, scrollable, slider, text, text_input, toggler,
};
use iced::{Alignment, Color, Element, Length};

use lastwave_core::{
    AppDatabase, AudioQualityTier, HomeFeedMode, MiniPlayerStyle, NowPlayingStyle, SettingsSection,
    ThemeVariant, UiVibe, hex_label,
};
use lastwave_services::{LyricsProviderId, normalize_lb_server};

use crate::icons::{IconKind, icon_label, ui_icon};
use crate::theme::{
    UiColors, box_style, chip_button_style, color_from_hex, input_style, menu_style,
    nav_button_style, panel_style, pick_list_style, pill_button_style, resize_handle_style,
    scrollable_style, slider_style,
    toggler_style,
};
use crate::{LastWaveApp, Message, ResizeTarget};

fn setting_card<'a>(
    c: UiColors,
    title: &'a str,
    subtitle: &'a str,
    body: Element<'a, Message>,
) -> Element<'a, Message> {
    container(
        column![
            text(title).size(15).color(c.text_primary),
            text(subtitle).size(11).color(c.text_tertiary),
            container(Space::new(Length::Fill, 1))
                .style(move |_| box_style(Color { a: 0.22, ..c.outline_soft }, Color::TRANSPARENT, 0.0)),
            body,
        ]
        .spacing(10),
    )
    .width(Length::Fill)
    .padding(16)
    .style(panel_style(c, c.surface_raised, 14.0))
    .into()
}

fn toggle_row<'a>(
    c: UiColors,
    title: &'a str,
    subtitle: &'a str,
    checked: bool,
    on_toggle: Message,
) -> Element<'a, Message> {
    row![
        column![
            text(title).size(13).color(c.text_primary),
            text(subtitle).size(11).color(c.text_tertiary),
        ]
        .spacing(2)
        .width(Length::Fill),
        toggler(checked)
            .on_toggle(move |_| on_toggle.clone())
            .size(20)
            .style(toggler_style(c)),
    ]
    .align_y(Alignment::Center)
    .spacing(12)
    .into()
}

fn format_bytes(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

impl LastWaveApp {
    pub(crate) fn view_settings_page(&self, c: UiColors) -> Element<'_, Message> {
        let search_bar = container(
            text_input("Search settings (e.g. wavy, crossfade, lyrics, backup, cache)...", &self.settings_search)
                .on_input(Message::SettingsSearchChanged)
                .padding([8, 12])
                .size(13)
                .style(input_style(c)),
        )
        .width(Length::Fixed(340.0));

        let mut cat_col = Column::new().spacing(4).width(Length::Fill);
        for sec in SettingsSection::ALL {
            let active = self.settings_section == sec && self.settings_search.trim().is_empty();
            cat_col = cat_col.push(
                button(
                    row![
                        ui_icon(
                            Self::settings_section_icon(sec),
                            15.0,
                            if active { c.accent } else { c.text_tertiary },
                        ),
                        text(sec.label())
                            .size(13)
                            .color(if active { c.text_primary } else { c.text_secondary }),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([8, 12])
                .style(nav_button_style(c, active))
                .on_press(Message::SelectSettingsSection(sec)),
            );
        }

        let sidebar_w = self.prefs.lw_settings_sidebar_width.clamp(160.0, 340.0);
        let left_sidebar = container(
            column![
                text("SYSTEM").size(10).color(c.text_tertiary),
                text("Settings").size(22).color(c.text_primary),
                Space::new(1, 4),
                scrollable(cat_col).style(scrollable_style(c)),
            ]
            .spacing(6),
        )
        .width(Length::Fixed(sidebar_w))
        .height(Length::Fill)
        .padding([4, 10]);

        let resizing_sb = self.resizing == Some(ResizeTarget::SettingsSidebar);
        let divider = mouse_area(
            container(Space::new(Length::Fill, Length::Fill))
                .width(Length::Fixed(5.0))
                .height(Length::Fill)
                .style(resize_handle_style(c, resizing_sb)),
        )
        .on_press(Message::StartResize(ResizeTarget::SettingsSidebar))
        .interaction(iced::mouse::Interaction::ResizingHorizontally);

        let right_content: Element<'_, Message> = if !self.settings_search.trim().is_empty() {
            self.view_settings_search_results(c)
        } else {
            self.view_settings_section(c, self.settings_section)
        };

        let right_scroll = container(scrollable(right_content).style(scrollable_style(c)))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding([0, 8]);

        column![
            row![search_bar, horizontal_space()].align_y(Alignment::Center),
            row![left_sidebar, divider, right_scroll]
                .spacing(8)
                .height(Length::Fill),
        ]
        .spacing(14)
        .height(Length::Fill)
        .into()
    }

    fn settings_section_icon(sec: SettingsSection) -> IconKind {
        match sec {
            SettingsSection::General => IconKind::Settings,
            SettingsSection::Playback => IconKind::Play,
            SettingsSection::Audio => IconKind::Sliders,
            SettingsSection::Downloads => IconKind::Download,
            SettingsSection::Library => IconKind::Folder,
            SettingsSection::Lyrics => IconKind::Lyrics,
            SettingsSection::Appearance => IconKind::Palette,
            SettingsSection::LastFm => IconKind::HeartFilled,
            SettingsSection::Integrations => IconKind::Plug,
            SettingsSection::Sources => IconKind::Cloud,
            SettingsSection::Experimental => IconKind::Flask,
            SettingsSection::About => IconKind::Info,
        }
    }

    fn view_settings_search_results(&self, c: UiColors) -> Element<'_, Message> {
        let q = self.settings_search.trim().to_lowercase();
        let matches: Vec<(SettingsSection, &'static str)> = [
            (SettingsSection::General, "behaviour close button minimize tray backup export import cached data clear diagnostics verbose logs"),
            (SettingsSection::Playback, "playback autoplay similar tracks crossfade duration automix skip silence speed replaygain normalization"),
            (SettingsSection::Audio, "audio output device dac pipewire alsa bit perfect exclusive equalizer preset eq signal path"),
            (SettingsSection::Downloads, "downloads quality tier storage directory folder embed synchronized lrc lyrics offline"),
            (SettingsSection::Library, "library local folders music scan hidden excluded tracks recommendation restore"),
            (SettingsSection::Lyrics, "lyrics word-by-word character-by-character karaoke sweep provider romanization translation language"),
            (SettingsSection::Appearance, "appearance vibe style sleek minimal ambient glass theme graphite amoled pearl noctalia material shell live sync dynamic accent wavy progress seekbar now playing mini player ui scale"),
            (SettingsSection::LastFm, "last.fm listenbrainz scrobbling api key secret session disconnect"),
            (SettingsSection::Integrations, "integrations listenbrainz scrobble token maloja koito spotify sp_dc cookie playlist liked discord rich presence mpris dbus media controls jam"),
            (SettingsSection::Sources, "sources streaming lossless quality addons manifest server url"),
            (SettingsSection::Experimental, "experimental labs canvas visualizer dsp character sync"),
            (SettingsSection::About, "about rustwave lastwave rust iced cpal symphonia biquad rusqlite license version"),
        ]
        .into_iter()
        .filter(|(sec, keywords)| {
            sec.label().to_lowercase().contains(&q) || keywords.contains(&q.as_str())
        })
        .collect();

        let mut col = Column::new().spacing(14).width(Length::Fill);
        col = col.push(
            text(format!(
                "{} matching section(s) for \"{}\"",
                matches.len(),
                self.settings_search.trim()
            ))
            .size(13)
            .color(c.text_secondary),
        );
        if matches.is_empty() {
            col = col.push(
                container(
                    text("No settings matched your query. Clear the search box to browse all 12 categories.")
                        .size(13)
                        .color(c.text_tertiary),
                )
                .padding(16)
                .style(move |_| box_style(c.surface_raised, c.outline_soft, 10.0)),
            );
        } else {
            for (sec, _) in matches {
                col = col.push(
                    button(
                        text(format!("Section · {}", sec.label()))
                            .size(12)
                            .color(c.accent),
                    )
                    .style(nav_button_style(c, false))
                    .on_press(Message::SelectSettingsSection(sec)),
                );
                col = col.push(self.view_settings_section(c, sec));
            }
        }
        col.into()
    }

    fn view_settings_section(&self, c: UiColors, sec: SettingsSection) -> Element<'_, Message> {
        let mut col = Column::new().spacing(12).width(Length::Fill);
        match sec {
            SettingsSection::General => {
                col = col.push(setting_card(
                    c,
                    "Behaviour",
                    "Startup and window defaults",
                    toggle_row(
                        c,
                        "Close button minimize to tray",
                        "Keep the player running in the background when the window closes.",
                        self.prefs.lw_close_to_tray,
                        Message::ToggleCloseToTray,
                    ),
                ));

                let backup_path = AppDatabase::default_data_dir().join("rustwave-backup.json");
                col = col.push(setting_card(
                    c,
                    "Backup",
                    "Move your playlists, liked tracks, and settings to another device",
                    column![
                        text("Playlists, liked tracks, exclusions and settings. Accounts, cookies and API keys are never included.")
                            .size(12)
                            .color(c.text_secondary),
                        row![
                            button(text("Export backup").size(12))
                                .padding([8, 16])
                                .style(pill_button_style(c, true))
                                .on_press(Message::ExportBackup),
                            button(text("Import backup").size(12))
                                .padding([8, 16])
                                .style(pill_button_style(c, false))
                                .on_press(Message::ImportBackup),
                        ]
                        .spacing(10),
                        text(format!("Target file: {}", backup_path.display()))
                            .size(11)
                            .color(c.text_tertiary),
                    ]
                    .spacing(10)
                    .into(),
                ));

                let (count, bytes) = self.cache_stats;
                col = col.push(setting_card(
                    c,
                    "Cached data",
                    "Pages and lyrics saved on this device so they open instantly",
                    column![
                        text(format!("{count} saved items · {}", format_bytes(bytes)))
                            .size(13)
                            .color(c.text_primary),
                        row![
                            button(text("Clear cached data").size(12))
                                .padding([8, 14])
                                .style(pill_button_style(c, false))
                                .on_press(Message::ClearCachedData),
                        ],
                        text("Saved copies open instantly and refresh in the background. Downloads, artwork and your library are not affected.")
                            .size(11)
                            .color(c.text_tertiary),
                    ]
                    .spacing(10)
                    .into(),
                ));

                col = col.push(setting_card(
                    c,
                    "Diagnostics",
                    "Local telemetry for troubleshooting — nothing is uploaded",
                    column![
                        toggle_row(
                            c,
                            "Verbose logging",
                            "Adds per-request detail for stream clients, audio probes, and lyrics races.",
                            self.prefs.lw_verbose_logs,
                            Message::ToggleVerboseLogging,
                        ),
                        text(format!(
                            "Data dir: {}",
                            AppDatabase::default_data_dir().display()
                        ))
                        .size(11)
                        .color(c.text_tertiary),
                    ]
                    .spacing(10)
                    .into(),
                ));
            }
            SettingsSection::Playback => {
                col = col.push(setting_card(
                    c,
                    "Queue & Transitions",
                    "Continuous listening, gapless flow, and radio continuation",
                    column![
                        toggle_row(
                            c,
                            "Autoplay similar tracks",
                            "Automatically extends the queue using radio tracks when reaching the end.",
                            self.prefs.lw_autoplay_similar,
                            Message::ToggleAutoplay,
                        ),
                        toggle_row(
                            c,
                            "Crossfade",
                            "Smoothly blends the end of a track into the next track.",
                            self.prefs.lw_crossfade_enabled,
                            Message::ToggleCrossfade,
                        ),
                        row![
                            text(format!(
                                "Crossfade duration: {}s",
                                self.prefs.lw_crossfade_seconds
                            ))
                            .size(12)
                            .color(c.text_secondary)
                            .width(Length::Fixed(165.0)),
                            slider(
                                0.0_f32..=12.0,
                                self.prefs.lw_crossfade_seconds as f32,
                                |v| Message::CrossfadeSecondsChanged(v.round() as u32),
                            )
                            .step(1.0_f32)
                            .style(slider_style(c)),
                        ]
                        .align_y(Alignment::Center)
                        .spacing(12),
                        toggle_row(
                            c,
                            "Automix",
                            "Beat-aware smooth transitions on compatible radio playlists.",
                            self.prefs.lw_automix_enabled,
                            Message::ToggleAutomix,
                        ),
                        toggle_row(
                            c,
                            "Skip silence",
                            "Trims dead leading and trailing digital silence.",
                            self.prefs.lw_skip_silence,
                            Message::ToggleSkipSilence,
                        ),
                    ]
                    .spacing(12)
                    .into(),
                ));

                col = col.push(setting_card(
                    c,
                    "Speed & Loudness",
                    "Playback tempo control and ReplayGain volume leveling",
                    column![
                        row![
                            text(format!("Playback speed: {:.2}x", self.prefs.lw_playback_speed))
                                .size(13)
                                .color(c.text_primary)
                                .width(Length::Fixed(175.0)),
                            slider(
                                0.5_f32..=2.0,
                                self.prefs.lw_playback_speed,
                                Message::PlaybackSpeedChanged,
                            )
                            .step(0.05_f32)
                            .style(slider_style(c)),
                            button(text("Reset 1.0x").size(11))
                                .padding([5, 10])
                                .style(pill_button_style(c, false))
                                .on_press(Message::PlaybackSpeedChanged(1.0)),
                        ]
                        .align_y(Alignment::Center)
                        .spacing(10),
                        toggle_row(
                            c,
                            "ReplayGain normalization",
                            "Balances perceived loudness across quiet and loud masters.",
                            self.prefs.lw_replay_gain_enabled,
                            Message::ToggleReplayGain,
                        ),
                    ]
                    .spacing(12)
                    .into(),
                ));
            }
            SettingsSection::Audio => {
                let mut dev_col = Column::new().spacing(6);
                for dev in &self.output_devices {
                    let active = self.prefs.lw_audio_device_id == dev.id
                        || (self.prefs.lw_audio_device_id.is_empty() && dev.is_default);
                    let max_hz = dev.formats.iter().map(|f| f.sample_rate_hz).max().unwrap_or(48000);
                    let label = if dev.is_default {
                        format!("{} · {} (Default · {} Hz)", dev.name, dev.host_name, max_hz)
                    } else {
                        format!("{} · {} ({} Hz)", dev.name, dev.host_name, max_hz)
                    };
                    dev_col = dev_col.push(
                        button(
                            row![
                                text(label)
                                    .size(12)
                                    .color(if active { c.text_primary } else { c.text_secondary }),
                                horizontal_space(),
                                text(if active { "Active" } else { "" })
                                    .size(11)
                                    .color(c.accent),
                            ]
                            .align_y(Alignment::Center),
                        )
                        .width(Length::Fill)
                        .padding([8, 12])
                        .style(nav_button_style(c, active))
                        .on_press(Message::SelectOutputDevice(dev.id.clone())),
                    );
                }

                col = col.push(setting_card(
                    c,
                    "Output Device (cpal / PipeWire / ALSA)",
                    "Select physical DAC or desktop mixer device",
                    column![
                        row![
                            text(format!("Active device: {}", self.snap.output_device_name))
                                .size(12)
                                .color(c.text_secondary)
                                .width(Length::Fill),
                            button(text("Refresh DACs").size(11))
                                .padding([6, 12])
                                .style(pill_button_style(c, false))
                                .on_press(Message::RefreshDevices),
                        ]
                        .align_y(Alignment::Center),
                        dev_col,
                    ]
                    .spacing(10)
                    .into(),
                ));

                let negotiated = self
                    .snap
                    .output_format
                    .map(|f| format!("{} Hz · {}-bit · {}ch", f.sample_rate_hz, f.bit_depth, f.channels))
                    .unwrap_or_else(|| "Idle / not opened".into());
                col = col.push(setting_card(
                    c,
                    "Signal Path & Bit-Perfect DSP",
                    "Hardware sample rate negotiation and bypass rules",
                    column![
                        toggle_row(
                            c,
                            "Bit-perfect output mode",
                            "Requests native track sample rate and bypasses 10-band EQ while active.",
                            self.prefs.lw_bit_perfect,
                            Message::ToggleBitPerfect,
                        ),
                        toggle_row(
                            c,
                            "Prefer exclusive hardware device access",
                            "When supported by backend, opens direct hardware stream.",
                            self.prefs.lw_exclusive_output,
                            Message::ToggleExclusiveOutput,
                        ),
                        text(format!("Current signal path: {negotiated} · {}", self.snap.bit_perfect_status.label()))
                            .size(12)
                            .color(c.accent),
                    ]
                    .spacing(10)
                    .into(),
                ));

                col = col.push(setting_card(
                    c,
                    "10-Band Parametric Equalizer",
                    "Real-time biquad IIR filter bank & AutoEq headphone compensation",
                    column![
                        toggle_row(
                            c,
                            "Enable 10-band Equalizer",
                            "Applies active preset or headphone curve during DSP mixing.",
                            self.prefs.lw_eq_enabled,
                            Message::ToggleEqEnabled,
                        ),
                        row![
                            text(format!(
                                "Preset: {} · Headphone profile: {}",
                                self.prefs.lw_eq_preset, self.prefs.lw_headphone_profile_id
                            ))
                            .size(12)
                            .color(c.text_secondary)
                            .width(Length::Fill),
                            button(text("Open Equalizer").size(12))
                                .padding([6, 14])
                                .style(pill_button_style(c, true))
                                .on_press(Message::ToggleEqualizer),
                        ]
                        .align_y(Alignment::Center),
                    ]
                    .spacing(10)
                    .into(),
                ));
            }
            SettingsSection::Downloads => {
                let mut dl_tiers = Row::new().spacing(8);
                for tier in AudioQualityTier::ALL {
                    let active = self.prefs.lw_download_quality == tier.code();
                    dl_tiers = dl_tiers.push(
                        button(text(tier.label()).size(11))
                            .padding([6, 10])
                            .style(pill_button_style(c, active))
                            .on_press(Message::SelectDownloadQuality(tier)),
                    );
                }
                col = col.push(setting_card(
                    c,
                    "Download Quality",
                    "Target format and container quality when saving tracks offline",
                    dl_tiers.wrap().into(),
                ));

                col = col.push(setting_card(
                    c,
                    "Storage Location & Lyrics Sidecar",
                    "Directory for offline downloads and embedded metadata",
                    column![
                        text_input("Download directory path...", &self.prefs.lw_download_dir)
                            .on_input(Message::DownloadDirChanged)
                            .padding(8)
                            .style(input_style(c)),
                        text(format!("{} offline track(s) stored in library", self.downloaded_tracks.len()))
                            .size(12)
                            .color(c.text_secondary),
                        toggle_row(
                            c,
                            "Save synchronized lyrics (.lrc)",
                            "Writes matching .lrc sidecar files alongside offline audio downloads.",
                            self.prefs.lw_download_embed_lyrics,
                            Message::ToggleDownloadEmbedLyrics,
                        ),
                    ]
                    .spacing(10)
                    .into(),
                ));
            }
            SettingsSection::Library => {
                let mut folder_col = Column::new().spacing(6);
                if self.local_folders.is_empty() {
                    folder_col = folder_col.push(
                        text("No local folders added yet.").size(12).color(c.text_tertiary),
                    );
                } else {
                    for f in &self.local_folders {
                        folder_col = folder_col.push(icon_label(
                            IconKind::Folder,
                            f,
                            14.0,
                            12.0,
                            c.text_secondary,
                        ));
                    }
                }
                col = col.push(setting_card(
                    c,
                    "Local Music Folders",
                    "Index local FLAC, WAV, MP3, OGG and M4A files with Lofty tag parsing",
                    column![
                        row![
                            text_input("Enter folder path (e.g. /home/user/Music)...", &self.local_folder_input)
                                .on_input(Message::LocalFolderInputChanged)
                                .padding(8)
                                .style(input_style(c)),
                            button(text("Add").size(12))
                                .padding([8, 14])
                                .style(pill_button_style(c, true))
                                .on_press(Message::AddLocalFolder),
                            button(text("Rescan").size(12))
                                .padding([8, 14])
                                .style(pill_button_style(c, false))
                                .on_press(Message::ScanLocalLibrary),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        folder_col,
                        text(format!("{} local track(s) indexed", self.local_tracks.len()))
                            .size(11)
                            .color(c.text_tertiary),
                    ]
                    .spacing(10)
                    .into(),
                ));

                let mut excl_col = Column::new().spacing(6);
                if self.exclusion_rows.is_empty() {
                    excl_col = excl_col.push(
                        text("No hidden recommendations. Right-click any track and choose Don't Recommend to add one.")
                            .size(12)
                            .color(c.text_tertiary),
                    );
                } else {
                    for (key, name, artist) in self.exclusion_rows.iter().take(25) {
                        excl_col = excl_col.push(
                            row![
                                text(format!("{name} — {artist}"))
                                    .size(12)
                                    .color(c.text_secondary)
                                    .width(Length::Fill),
                                button(text("Restore").size(11))
                                    .padding([4, 10])
                                    .style(pill_button_style(c, false))
                                    .on_press(Message::RemoveExclusion(key.clone())),
                            ]
                            .align_y(Alignment::Center),
                        );
                    }
                }
                col = col.push(setting_card(
                    c,
                    "Hidden Recommendations",
                    "Tracks excluded from personalized shelves and radio recommendations",
                    excl_col.into(),
                ));
            }
            SettingsSection::Lyrics => {
                let default_pid = LyricsProviderId::ALL
                    .iter()
                    .copied()
                    .find(|p| p.id() == self.prefs.lw_preferred_lyrics_provider)
                    .unwrap_or(LyricsProviderId::Auto);

                col = col.push(setting_card(
                    c,
                    "Karaoke & Precision Sync",
                    "Word-by-word and smooth intra-word character animation",
                    column![
                        toggle_row(
                            c,
                            "Word-by-word sync",
                            "Prefer providers delivering TTML, KRC, and enhanced syllable timings.",
                            self.prefs.lw_word_by_word_lyrics,
                            Message::ToggleWordByWordLyrics,
                        ),
                        toggle_row(
                            c,
                            "Character-by-character sweep",
                            "Animates individual characters smoothly across each active syllable.",
                            self.prefs.lw_char_by_char_lyrics,
                            Message::ToggleCharByCharLyrics,
                        ),
                        toggle_row(
                            c,
                            "Active character glow",
                            "Highlights active karaoke words and sweeping characters with luminous accent glow.",
                            self.prefs.lw_lyrics_glow,
                            Message::ToggleLyricsGlow,
                        ),
                        toggle_row(
                            c,
                            "Show synced lyrics panel in Now Playing",
                            "Displays borderless floating lyrics beside the artwork (toggle anytime from Now Playing -> ...).",
                            self.prefs.lw_now_playing_lyrics_visible,
                            Message::ToggleNowPlayingLyricsVisible,
                        ),
                        row![
                            text("Lyrics sync offset")
                                .size(12)
                                .color(c.text_secondary)
                                .width(Length::Fixed(165.0)),
                            button(text("-0.2s").size(11))
                                .padding([5, 10])
                                .style(pill_button_style(c, false))
                                .on_press(Message::AdjustLyricsOffsetMs(-200)),
                            text(format!("{:+.1}s", self.prefs.lw_lyrics_offset_ms as f32 / 1000.0))
                                .size(12)
                                .color(c.text_primary),
                            button(text("+0.2s").size(11))
                                .padding([5, 10])
                                .style(pill_button_style(c, false))
                                .on_press(Message::AdjustLyricsOffsetMs(200)),
                            button(text("Reset").size(11))
                                .padding([5, 10])
                                .style(pill_button_style(c, false))
                                .on_press(Message::AdjustLyricsOffsetMs(-self.prefs.lw_lyrics_offset_ms)),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                        row![
                            text("Lyrics text size")
                                .size(12)
                                .color(c.text_secondary)
                                .width(Length::Fixed(165.0)),
                            button(text(if self.prefs.lw_lyrics_font_scale < 0.92 {
                                "Compact"
                            } else if self.prefs.lw_lyrics_font_scale > 1.10 {
                                "Large"
                            } else {
                                "Medium"
                            }).size(11))
                            .padding([5, 12])
                            .style(pill_button_style(c, false))
                            .on_press(Message::CycleLyricsTextSize),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(12)
                    .into(),
                ));

                col = col.push(setting_card(
                    c,
                    "Default Lyrics Provider",
                    "Preferred source attempted before the 15-provider race",
                    column![
                        row![
                            text("Preferred source").size(13).color(c.text_secondary).width(Length::Fill),
                            pick_list(
                                LyricsProviderId::ALL,
                                Some(default_pid),
                                Message::SelectDefaultLyricsProvider,
                            )
                            .width(Length::Fixed(210.0))
                            .padding([7, 12])
                            .style(pick_list_style(c))
                            .menu_style(menu_style(c)),
                        ]
                        .align_y(Alignment::Center),
                        text("Includes Auto (3-wave race), LastWave, Apple Music, LRCLIB, lrc.red, BetterLyrics, LyricsPlus, Unison, Kugou KRC, Catalog (Musixmatch), Genius, and Megalobiz.")
                            .size(11)
                            .color(c.text_tertiary),
                    ]
                    .spacing(10)
                    .into(),
                ));

                col = col.push(setting_card(
                    c,
                    "Romanization & Translation",
                    "Reading aids for Japanese, Korean, Chinese, and international lyrics",
                    column![
                        toggle_row(
                            c,
                            "Show romanization / transliteration",
                            "Displays romanized sub-lines underneath synced lyrics when available.",
                            self.prefs.lw_romanize_lyrics,
                            Message::ToggleRomanizeLyrics,
                        ),
                        toggle_row(
                            c,
                            "Translate lyrics",
                            "Enables automatic lyrics translation when opening lyrics view.",
                            self.prefs.lw_translate_lyrics,
                            Message::ToggleTranslateLyrics,
                        ),
                        row![
                            text("Target language code")
                                .size(12)
                                .color(c.text_secondary)
                                .width(Length::Fixed(165.0)),
                            text_input("en", &self.prefs.lw_translation_target_lang)
                                .on_input(Message::TranslationLangChanged)
                                .width(Length::Fixed(90.0))
                                .padding([6, 10])
                                .style(input_style(c)),
                        ]
                        .align_y(Alignment::Center),
                    ]
                    .spacing(10)
                    .into(),
                ));
            }
            SettingsSection::Appearance => {
                let vibe_card_btn = |vibe: UiVibe,
                                     icon: IconKind,
                                     title: &'static str,
                                     desc: &'static str|
                 -> Element<'_, Message> {
                    let active = self.prefs.lw_ui_vibe == vibe;
                    let badge = if active { "ACTIVE" } else { "SELECT" };
                    button(
                        column![
                            row![
                                ui_icon(
                                    icon,
                                    16.0,
                                    if active { c.accent } else { c.text_secondary },
                                ),
                                text(title)
                                    .size(13)
                                    .color(if active { c.text_primary } else { c.text_secondary }),
                                horizontal_space(),
                                container(
                                    text(badge)
                                        .size(9)
                                        .color(if active { c.accent } else { c.text_tertiary }),
                                )
                                .padding([2, 7])
                                .style(move |_| box_style(
                                    if active {
                                        iced::Color { a: 0.16, ..c.accent }
                                    } else {
                                        iced::Color { a: 0.35, ..c.surface_overlay }
                                    },
                                    iced::Color::TRANSPARENT,
                                    999.0,
                                )),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                            text(desc).size(11).color(c.text_tertiary),
                        ]
                        .spacing(6),
                    )
                    .padding([12, 14])
                    .width(Length::FillPortion(1))
                    .style(chip_button_style(c, active))
                    .on_press(Message::SelectUiVibe(vibe))
                    .into()
                };

                col = col.push(setting_card(
                    c,
                    "Interface Style (UI Vibe)",
                    "Switch anytime between crisp opaque surfaces and frosted ambient glass",
                    row![
                        vibe_card_btn(
                            UiVibe::Sleek,
                            IconKind::Sliders,
                            "Sleek Minimal",
                            "Solid tiered surfaces, whisper-thin hairlines, high focus.",
                        ),
                        vibe_card_btn(
                            UiVibe::Glass,
                            IconKind::Sparkles,
                            "Ambient Glass",
                            "Translucent tinted panels over a subtle accent nebula.",
                        ),
                    ]
                    .spacing(10)
                    .into(),
                ));

                let noctalia_src = self
                    .noctalia_load
                    .as_ref()
                    .and_then(|n| n.source_path.as_ref())
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "Not found (using built-in Material palette fallback)".into());
                let noctalia_pal = self.colors_palette();

                let mut theme_row = Row::new().spacing(8);
                theme_row = theme_row
                    .push(
                        button(text("Graphite (Dark)").size(12))
                            .padding([8, 14])
                            .style(pill_button_style(
                                c,
                                self.prefs.lw_theme_variant == ThemeVariant::Graphite,
                            ))
                            .on_press(Message::SelectTheme(ThemeVariant::Graphite)),
                    )
                    .push(
                        button(text("AMOLED (Pure Black)").size(12))
                            .padding([8, 14])
                            .style(pill_button_style(
                                c,
                                self.prefs.lw_theme_variant == ThemeVariant::Amoled,
                            ))
                            .on_press(Message::SelectTheme(ThemeVariant::Amoled)),
                    )
                    .push(
                        button(text("Pearl (Light)").size(12))
                            .padding([8, 14])
                            .style(pill_button_style(
                                c,
                                self.prefs.lw_theme_variant == ThemeVariant::Pearl,
                            ))
                            .on_press(Message::SelectTheme(ThemeVariant::Pearl)),
                    )
                    .push(
                        button(text("Noctalia (Live Sync)").size(12))
                            .padding([8, 14])
                            .style(pill_button_style(
                                c,
                                self.prefs.lw_theme_variant == ThemeVariant::Noctalia,
                            ))
                            .on_press(Message::SelectTheme(ThemeVariant::Noctalia)),
                    );

                let swatch = |label: &'static str, hex: u32| -> Element<'_, Message> {
                    let col = color_from_hex(hex, 1.0);
                    row![
                        container(Space::new(14, 14))
                            .style(move |_| box_style(col, c.outline, 4.0)),
                        text(format!("{label} {}", hex_label(hex)))
                            .size(10)
                            .color(c.text_secondary),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center)
                    .into()
                };

                col = col.push(setting_card(
                    c,
                    "Color Palette & Noctalia Integration",
                    "RustWave signature dark/light modes and live Noctalia Shell Material You sync",
                    column![
                        theme_row.wrap(),
                        container(
                            column![
                                row![
                                    text("Noctalia Theme Source").size(12).color(c.text_primary),
                                    horizontal_space(),
                                    button(icon_label(
                                        IconKind::Refresh,
                                        "Reload Colors",
                                        13.0,
                                        11.0,
                                        c.text_primary,
                                    ))
                                        .padding([5, 10])
                                        .style(pill_button_style(c, false))
                                        .on_press(Message::ReloadNoctaliaTheme),
                                ]
                                .align_y(Alignment::Center),
                                text(noctalia_src).size(11).color(c.text_tertiary),
                                row![
                                    swatch("Bg", noctalia_pal.background),
                                    swatch("Surface", noctalia_pal.surface),
                                    swatch("Accent", noctalia_pal.accent),
                                    swatch("Text", noctalia_pal.text_primary),
                                ]
                                .spacing(12)
                                .align_y(Alignment::Center),
                            ]
                            .spacing(8),
                        )
                        .padding(10)
                        .width(Length::Fill)
                        .style(panel_style(c, c.surface, 10.0)),
                        toggle_row(
                            c,
                            "Dynamic accent from active track (ignored in Noctalia mode)",
                            "Shifts player accent glow dynamically when switching tracks.",
                            self.prefs.lw_dynamic_accent,
                            Message::ToggleDynamicAccent,
                        ),
                    ]
                    .spacing(12)
                    .into(),
                ));

                let mut np_row = row![].spacing(8);
                for (st, label) in [
                    (NowPlayingStyle::FullBleed, "Full-Bleed"),
                    (NowPlayingStyle::Minimal, "Minimal"),
                    (NowPlayingStyle::Immersive, "Immersive"),
                ] {
                    np_row = np_row.push(
                        button(text(label).size(11))
                            .padding([6, 12])
                            .style(pill_button_style(c, self.prefs.lw_now_playing_style == st))
                            .on_press(Message::SelectNowPlayingStyle(st)),
                    );
                }

                let mut mini_row = Row::new().spacing(8);
                for (st, label) in [
                    (MiniPlayerStyle::Classic, "Classic"),
                    (MiniPlayerStyle::Compact, "Compact"),
                    (MiniPlayerStyle::Card, "Card"),
                    (MiniPlayerStyle::Ambient, "Ambient"),
                    (MiniPlayerStyle::Lyrics, "Lyrics"),
                ] {
                    mini_row = mini_row.push(
                        button(text(label).size(11))
                            .padding([6, 12])
                            .style(pill_button_style(c, self.prefs.lw_mini_style == st))
                            .on_press(Message::SelectMiniPlayerStyle(st)),
                    );
                }

                col = col.push(setting_card(
                    c,
                    "Player Dock & Layout",
                    "Seekbar visuals, Now Playing layout, and UI scaling",
                    column![
                        toggle_row(
                            c,
                            "UI & panel animations",
                            "Smoothly animates panel drawers, queue highlights, and playback indicators.",
                            self.prefs.lw_animations_enabled,
                            Message::ToggleAnimationsEnabled,
                        ),
                        toggle_row(
                            c,
                            "Wavy squiggly progress seekbar",
                            "Renders RustWave's animated sine-wave scrub bar in the player dock.",
                            self.prefs.lw_wavy_progress_bar,
                            Message::ToggleWavyProgressBar,
                        ),
                        row![
                            text("Now Playing style").size(12).color(c.text_secondary).width(Length::Fixed(145.0)),
                            np_row,
                        ]
                        .align_y(Alignment::Center),
                        row![
                            text("Mini-player style").size(12).color(c.text_secondary).width(Length::Fixed(145.0)),
                            mini_row.wrap(),
                        ]
                        .align_y(Alignment::Center),
                        row![
                            text(format!("UI Scale: {:.0}%", self.prefs.lw_ui_scale * 100.0))
                                .size(12)
                                .color(c.text_secondary)
                                .width(Length::Fixed(145.0)),
                            slider(
                                0.85_f32..=1.35,
                                self.prefs.lw_ui_scale,
                                Message::UiScaleChanged,
                            )
                            .step(0.05_f32)
                            .style(slider_style(c)),
                            button(text("100%").size(11))
                                .padding([4, 10])
                                .style(pill_button_style(c, false))
                                .on_press(Message::UiScaleChanged(1.0)),
                        ]
                        .align_y(Alignment::Center)
                        .spacing(8),
                    ]
                    .spacing(12)
                    .into(),
                ));

                let mut home_mode_row = row![].spacing(8);
                for mode in HomeFeedMode::ALL {
                    home_mode_row = home_mode_row.push(
                        button(text(mode.label()).size(11))
                            .padding([6, 12])
                            .style(pill_button_style(c, self.prefs.lw_home_feed_mode == *mode))
                            .on_press(Message::SelectHomeFeedMode(*mode)),
                    );
                }

                col = col.push(setting_card(
                    c,
                    "Home Feed & Discovery",
                    "Choose Spotify Home (sp_dc cookie), local quick-picks, and YouTube shelves",
                    column![
                        row![
                            text("Home source")
                                .size(12)
                                .color(c.text_secondary)
                                .width(Length::Fixed(145.0)),
                            home_mode_row,
                        ]
                        .align_y(Alignment::Center),
                        toggle_row(
                            c,
                            "Show Quick-Picks shortcuts grid",
                            "Displays Liked Songs, saved playlists, and recent tracks at the top of Home.",
                            self.prefs.lw_home_show_quick_picks,
                            Message::ToggleHomeQuickPicks,
                        ),
                        toggle_row(
                            c,
                            "Include YouTube Music discovery shelves",
                            "Appends anonymous YTM Home shelves beneath your personal feed.",
                            self.prefs.lw_home_include_yt,
                            Message::ToggleHomeIncludeYt,
                        ),
                    ]
                    .spacing(12)
                    .into(),
                ));
            }
            SettingsSection::LastFm => {
                col = col.push(setting_card(
                    c,
                    "Scrobbling & Account",
                    "Track listening history directly to your Last.fm profile",
                    column![
                        toggle_row(
                            c,
                            "Enable Last.fm scrobbling",
                            "Automatically scrobbles after 15+ seconds and updates Now Playing.",
                            self.prefs.lw_scrobbling_enabled,
                            Message::ToggleScrobbling,
                        ),
                        if self.prefs.is_authenticated() {
                            row![
                                text(format!("Signed in as @{}", self.prefs.lw_username))
                                    .size(13)
                                    .color(c.success)
                                    .width(Length::Fill),
                                button(text("Disconnect").size(11))
                                    .padding([6, 12])
                                    .style(pill_button_style(c, false))
                                    .on_press(Message::DisconnectLastFm),
                            ]
                            .align_y(Alignment::Center)
                        } else {
                            row![text("Session status: Guest mode (enter API credentials below)")
                                .size(12)
                                .color(c.text_tertiary)]
                        },
                    ]
                    .spacing(10)
                    .into(),
                ));

                col = col.push(setting_card(
                    c,
                    "Last.fm API Credentials",
                    "Stored locally in preferences.json (excluded from backups)",
                    column![
                        row![
                            text_input("API Key", &self.prefs.lw_lastfm_api_key)
                                .on_input(Message::LastFmKeyChanged)
                                .padding(8)
                                .style(input_style(c)),
                            text_input("API Secret", &self.prefs.lw_lastfm_api_secret)
                                .on_input(Message::LastFmSecretChanged)
                                .padding(8)
                                .style(input_style(c)),
                            button(text("Save Keys").size(12))
                                .padding([8, 16])
                                .style(pill_button_style(c, true))
                                .on_press(Message::SaveLastFmKeys),
                        ]
                        .spacing(8),
                    ]
                    .into(),
                ));

                let lb_summary = if self.prefs.is_listenbrainz_connected() {
                    format!(
                        "Connected as @{} ({})",
                        self.prefs.lw_lb_user,
                        normalize_lb_server(&self.prefs.lw_lb_server)
                    )
                } else {
                    "Not connected".to_string()
                };
                col = col.push(setting_card(
                    c,
                    "More Scrobblers · ListenBrainz",
                    "Scrobble simultaneously to ListenBrainz, Maloja, or Koito alongside Last.fm",
                    row![
                        text(lb_summary)
                            .size(12)
                            .color(if self.prefs.is_listenbrainz_connected() {
                                c.success
                            } else {
                                c.text_secondary
                            })
                            .width(Length::Fill),
                        button(text("Configure ListenBrainz").size(12))
                            .padding([7, 14])
                            .style(pill_button_style(c, false))
                            .on_press(Message::SelectSettingsSection(SettingsSection::Integrations)),
                    ]
                    .align_y(Alignment::Center)
                    .into(),
                ));
            }
            SettingsSection::Integrations => {
                let connected = self.prefs.is_spotify_connected();
                let status_label = if connected {
                    "Connected via sp_dc"
                } else {
                    "Not connected"
                };
                let mut sp_col = Column::new().spacing(10);
                sp_col = sp_col.push(
                    row![
                        text("Status").size(12).color(c.text_secondary),
                        horizontal_space(),
                        container(text(status_label).size(11).color(if connected {
                            c.accent
                        } else {
                            c.text_tertiary
                        }))
                        .padding([4, 10])
                        .style(move |_| box_style(c.surface, c.outline_soft, 999.0)),
                    ]
                    .align_y(Alignment::Center),
                );
                if let Some(ref note) = self.spotify_status {
                    sp_col = sp_col.push(text(note).size(12).color(c.text_secondary));
                }
                sp_col = sp_col.push(
                    text_input(
                        "Paste sp_dc value, sp_dc=... Cookie header, or DevTools cookie row...",
                        &self.spotify_sp_dc_input,
                    )
                    .on_input(Message::SpotifySpDcInputChanged)
                    .on_submit(Message::ConnectSpotifySpDc)
                    .padding(10)
                    .style(input_style(c))
                    .width(Length::Fill),
                );
                let mut btn_row = Row::new().spacing(8).align_y(Alignment::Center);
                btn_row = btn_row.push(
                    button(
                        text(if self.spotify_connecting {
                            "Verifying sp_dc..."
                        } else if connected {
                            "Update Cookie"
                        } else {
                            "Connect Spotify"
                        })
                        .size(12),
                    )
                    .padding([8, 14])
                    .style(pill_button_style(c, true))
                    .on_press(Message::ConnectSpotifySpDc),
                );
                if connected {
                    btn_row = btn_row.push(
                        button(text("Fetch My Playlists").size(12))
                            .padding([8, 14])
                            .style(pill_button_style(c, false))
                            .on_press(Message::LoadSpotifyPlaylists),
                    );
                    btn_row = btn_row.push(
                        button(text("Disconnect").size(12))
                            .padding([8, 14])
                            .style(pill_button_style(c, false))
                            .on_press(Message::DisconnectSpotify),
                    );
                }
                sp_col = sp_col.push(btn_row);

                col = col.push(setting_card(
                    c,
                    "Spotify Web Token (sp_dc)",
                    "Uses your open.spotify.com sp_dc cookie + TOTP exchange for private playlists and Liked Songs",
                    sp_col.into(),
                ));

                let lb_connected = self.prefs.is_listenbrainz_connected();
                let lb_status_label = if lb_connected {
                    if self.prefs.lw_lb_user.is_empty() {
                        "Connected".to_string()
                    } else {
                        format!("Connected as @{}", self.prefs.lw_lb_user)
                    }
                } else {
                    "Not connected".to_string()
                };
                let mut lb_col = Column::new().spacing(10);
                lb_col = lb_col.push(
                    row![
                        text("Account Status").size(12).color(c.text_secondary),
                        horizontal_space(),
                        container(text(lb_status_label).size(11).color(if lb_connected {
                            c.accent
                        } else {
                            c.text_tertiary
                        }))
                        .padding([4, 10])
                        .style(move |_| box_style(c.surface, c.outline_soft, 999.0)),
                    ]
                    .align_y(Alignment::Center),
                );
                lb_col = lb_col.push(toggle_row(
                    c,
                    "Enable ListenBrainz scrobbling & Love sync",
                    "Sends Now Playing, scrobbles after 15+ seconds (queued offline on errors), and syncs Likes.",
                    self.prefs.lw_lb_scrobbling_enabled,
                    Message::ToggleListenBrainzScrobbling,
                ));
                if let Some(ref note) = self.lb_status {
                    lb_col = lb_col.push(text(note).size(12).color(c.text_secondary));
                }
                lb_col = lb_col.push(
                    text_input(
                        "Paste your user token from listenbrainz.org/settings...",
                        &self.lb_token_input,
                    )
                    .on_input(Message::ListenBrainzTokenInputChanged)
                    .on_submit(Message::ConnectListenBrainz)
                    .padding(10)
                    .style(input_style(c))
                    .width(Length::Fill),
                );
                lb_col = lb_col.push(
                    text_input(
                        "Server URL (leave empty for https://api.listenbrainz.org — supports Maloja / Koito)",
                        &self.lb_server_input,
                    )
                    .on_input(Message::ListenBrainzServerInputChanged)
                    .on_submit(Message::ConnectListenBrainz)
                    .padding(10)
                    .style(input_style(c))
                    .width(Length::Fill),
                );
                let mut lb_btns = Row::new().spacing(8).align_y(Alignment::Center);
                lb_btns = lb_btns.push(
                    button(
                        text(if self.lb_connecting {
                            "Validating..."
                        } else if lb_connected {
                            "Update & Validate"
                        } else {
                            "Connect ListenBrainz"
                        })
                        .size(12),
                    )
                    .padding([8, 14])
                    .style(pill_button_style(c, true))
                    .on_press(Message::ConnectListenBrainz),
                );
                if lb_connected {
                    lb_btns = lb_btns.push(
                        button(text("Refresh Stats").size(12))
                            .padding([8, 14])
                            .style(pill_button_style(c, false))
                            .on_press(Message::LoadListenBrainzStats),
                    );
                    if self.lb_pending_count > 0 {
                        lb_btns = lb_btns.push(
                            button(text(format!("Sync {} Queued", self.lb_pending_count)).size(12))
                                .padding([8, 14])
                                .style(pill_button_style(c, false))
                                .on_press(Message::FlushListenBrainzQueue),
                        );
                    }
                    lb_btns = lb_btns.push(
                        button(text("Disconnect").size(12))
                            .padding([8, 14])
                            .style(pill_button_style(c, false))
                            .on_press(Message::DisconnectListenBrainz),
                    );
                }
                lb_col = lb_col.push(lb_btns.wrap());

                col = col.push(setting_card(
                    c,
                    "ListenBrainz Scrobbler (Maloja / Koito)",
                    "Paste your user token from listenbrainz.org/settings — works standalone or alongside Last.fm",
                    lb_col.into(),
                ));

                col = col.push(setting_card(
                    c,
                    "Desktop Presence & Media Controls",
                    "Native Linux D-Bus and Discord Rich Presence",
                    column![
                        toggle_row(
                            c,
                            "Discord Rich Presence",
                            "Broadcasts active track, artwork, and Listen Together / Get RustWave buttons to Discord.",
                            self.prefs.lw_discord_rpc_enabled,
                            Message::ToggleDiscordRpc,
                        ),
                        toggle_row(
                            c,
                            "MPRIS2 Desktop Integration",
                            "Exposes org.mpris.MediaPlayer2.rustwave over D-Bus for Noctalia, KDE, GNOME, and playerctl.",
                            self.prefs.lw_mpris_enabled,
                            Message::ToggleMpris,
                        ),
                    ]
                    .spacing(12)
                    .into(),
                ));
            }
            SettingsSection::Sources => {
                let mut tier_row = Row::new().spacing(8);
                for tier in AudioQualityTier::ALL {
                    let active = self.prefs.lw_lossless_quality == tier.code();
                    tier_row = tier_row.push(
                        button(text(tier.label()).size(11))
                            .padding([6, 10])
                            .style(pill_button_style(c, active))
                            .on_press(Message::SelectQualityTier(tier)),
                    );
                }

                col = col.push(setting_card(
                    c,
                    "Streaming Source Priority",
                    "Maximum streaming quality and lossless addon fallback",
                    column![
                        toggle_row(
                            c,
                            "Prefer lossless addons when configured",
                            "Queries custom BYOS FLAC/Hi-Res addon servers before falling back to JioSaavn / YouTube.",
                            self.prefs.lw_prefer_lossless_streaming,
                            Message::TogglePreferLossless,
                        ),
                        toggle_row(
                            c,
                            "JioSaavn 320 kbps source",
                            "Streams matched tracks in crisp 320 kbps AAC/MP3 from JioSaavn (96 kbps in Data Saver).",
                            self.prefs.lw_jiosaavn_enabled,
                            Message::ToggleJioSaavn,
                        ),
                        tier_row.wrap(),
                    ]
                    .spacing(12)
                    .into(),
                ));

                let mut addons_col = Column::new().spacing(6);
                if self.prefs.lw_addon_urls.is_empty() {
                    addons_col = addons_col.push(
                        text("No lossless addon URLs configured.").size(12).color(c.text_tertiary),
                    );
                } else {
                    for u in &self.prefs.lw_addon_urls {
                        addons_col = addons_col.push(
                            row![
                                text(u).size(12).color(c.text_secondary).width(Length::Fill),
                                button(text("Remove").size(11))
                                    .padding([4, 10])
                                    .style(pill_button_style(c, false))
                                    .on_press(Message::RemoveAddonUrl(u.clone())),
                            ]
                            .align_y(Alignment::Center),
                        );
                    }
                }
                col = col.push(setting_card(
                    c,
                    "Lossless Addon Servers (BYOS)",
                    "Configure external FLAC / Hi-Res resolver manifests",
                    column![
                        row![
                            text_input("https://your-addon.example/manifest.json", &self.addon_url_input)
                                .on_input(Message::AddonUrlInputChanged)
                                .padding(8)
                                .style(input_style(c)),
                            button(text("Add").size(12))
                                .padding([8, 16])
                                .style(pill_button_style(c, true))
                                .on_press(Message::AddAddonUrl),
                        ]
                        .spacing(8),
                        addons_col,
                    ]
                    .spacing(10)
                    .into(),
                ));
            }
            SettingsSection::Experimental => {
                col = col.push(setting_card(
                    c,
                    "Audio Canvas & Experimental DSP",
                    "Preview features and real-time GPU visualizer canvases",
                    column![
                        toggle_row(
                            c,
                            "Experimental Audio Canvas Visualizer",
                            "Displays reactive spectrum bars in the Canvas side panel synced to audio RMS.",
                            self.prefs.lw_experimental_canvas_visualizer,
                            Message::ToggleExperimentalCanvas,
                        ),
                        text("Pure-Rust progressive HTTP Range streaming + character-level karaoke interpolation are active by default.")
                            .size(11)
                            .color(c.text_tertiary),
                    ]
                    .spacing(10)
                    .into(),
                ));
            }
            SettingsSection::About => {
                col = col.push(setting_card(
                    c,
                    "RustWave · Pure Rust Fork of LastWave",
                    "Unofficial pure-Rust fork of Clash-Projects/LastWave-Desktop (github.com/elyxified/rustwave)",
                    column![
                        row![
                            iced_image(self.app_logo_handle.clone())
                                .width(Length::Fixed(48.0))
                                .height(Length::Fixed(48.0)),
                            column![
                                text("RustWave").size(16).color(c.text_primary),
                                text("Pure-Rust Linux Desktop Client · @elyxified")
                                    .size(12)
                                    .color(c.text_secondary),
                            ]
                            .spacing(3),
                        ]
                        .spacing(12)
                        .align_y(Alignment::Center),
                        text("GUI Framework: iced 0.13 (Hardware-accelerated Vulkan/OpenGL/Wayland & X11)")
                            .size(12)
                            .color(c.text_primary),
                        text("Audio Engine: cpal + symphonia (pure-Rust decode) + biquad 10-band IIR EQ")
                            .size(12)
                            .color(c.text_secondary),
                        text("Storage & Integration: rusqlite (WAL) + zbus MPRIS2 + Discord IPC + lofty tagger")
                            .size(12)
                            .color(c.text_secondary),
                        text("Lyrics Engine: 15-provider staggered race (TTML, KRC, Enhanced LRC, LyricsPlus, Apple Music, LRCLIB)")
                            .size(12)
                            .color(c.text_secondary),
                        text("Zero libmpv · Zero Node/Electron · Credit: Clash-Projects/LastWave-Desktop · Fork by @elyxified")
                            .size(11)
                            .color(c.accent),
                    ]
                    .spacing(8)
                    .into(),
                ));
            }
        }
        col.into()
    }
}
