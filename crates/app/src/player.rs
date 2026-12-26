//! Plays sound files. Videos go to another program.

use crate::theme::palette;
use crate::ui::*;
use gpui_kit::assets::IconName;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rodio::{Decoder, OutputStream, Sink, Source as _};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LOOK: Duration = Duration::from_millis(250);

fn ends_with(path: &Path, endings: &[&str]) -> bool {
    let ending = path.extension().and_then(|e| e.to_str());
    ending.is_some_and(|e| endings.contains(&e.to_ascii_lowercase().as_str()))
}

fn is_sound(path: &Path) -> bool {
    ends_with(path, &["wav", "mp3", "flac", "ogg", "oga", "m4a", "aac"])
}

pub fn is_media(path: &Path) -> bool {
    let video = ["mp4", "m4v", "mov", "webm", "mkv", "avi", "ogv", "opus"];
    is_sound(path) || ends_with(path, &video)
}

struct Playing {
    sink: Sink,
    /// The sound ends with it.
    _stream: OutputStream,
}

pub struct Player {
    path: PathBuf,
    playing: Option<Playing>,
    length: Option<Duration>,
    error: Option<String>,
    slider: Entity<SliderState>,
    _slider: Subscription,
    _ticks: Task<()>,
}

fn open(path: &Path) -> Result<Decoder<BufReader<File>>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    Decoder::new(BufReader::new(file)).map_err(|e| e.to_string())
}

impl Player {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let slider = cx.new(|_| SliderState::new().max(1.).step(0.001).default_value(0.));
        let moved = cx.subscribe(&slider, |this, _, event: &SliderEvent, cx| {
            if let SliderEvent::Release(value) = event {
                this.seek(value.end(), cx);
            }
        });
        let mut this = Self {
            path,
            playing: None,
            length: None,
            error: None,
            slider,
            _slider: moved,
            _ticks: Task::ready(()),
        };
        if is_sound(&this.path) {
            match open(&this.path) {
                Ok(sound) => this.length = sound.total_duration(),
                Err(error) => this.error = Some(error),
            }
        }
        this
    }

    fn is_playing(&self) -> bool {
        let playing = self.playing.as_ref();
        playing.is_some_and(|p| !p.sink.is_paused() && !p.sink.empty())
    }

    fn at(&self) -> Duration {
        let at = self.playing.as_ref().map(|p| p.sink.get_pos());
        at.unwrap_or_default()
    }

    fn start(&self) -> Result<Playing, String> {
        let (stream, handle) =
            OutputStream::try_default().map_err(|e| format!("no way to play sound: {e}"))?;
        let sink = Sink::try_new(&handle).map_err(|e| e.to_string())?;
        sink.append(open(&self.path)?);
        Ok(Playing {
            sink,
            _stream: stream,
        })
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        match &self.playing {
            Some(playing) if self.is_playing() => playing.sink.pause(),
            Some(playing) if !playing.sink.empty() => playing.sink.play(),
            _ => match self.start() {
                Ok(playing) => self.playing = Some(playing),
                Err(error) => self.error = Some(error),
            },
        }
        self.follow(window, cx);
        cx.notify();
    }

    /// Moves the slider along while there is sound.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._ticks = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let going = this.update_in(cx, |this, window, cx| {
                    let going = this.is_playing();
                    if this.playing.as_ref().is_some_and(|p| p.sink.empty()) {
                        this.playing = None;
                    }
                    if let Some(length) = this.length {
                        let part = this.at().as_secs_f32() / length.as_secs_f32().max(0.001);
                        this.slider
                            .update(cx, |slider, cx| slider.set_value(part.min(1.), window, cx));
                    }
                    cx.notify();
                    going
                });
                if !going.unwrap_or(false) {
                    return;
                }
            }
        });
    }

    fn seek(&mut self, part: f32, cx: &mut Context<Self>) {
        let Some(length) = self.length else { return };
        if self.playing.is_none() {
            match self.start() {
                Ok(playing) => {
                    playing.sink.pause();
                    self.playing = Some(playing);
                }
                Err(error) => self.error = Some(error),
            }
        }
        if let Some(playing) = &self.playing
            && let Err(error) = playing.sink.try_seek(length.mul_f32(part.clamp(0., 1.)))
        {
            self.error = Some(format!("cannot jump there: {error}"));
        }
        cx.notify();
    }
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Render for Player {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette(cx);
        let playing = self.is_playing();
        let sound = is_sound(&self.path);
        let path = self.path.clone();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let time = match self.length {
            Some(length) => format!("{} / {}", clock(self.at()), clock(length)),
            None => clock(self.at()),
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_4()
            .child(div().max_w_full().truncate().child(visible(&name)))
            .when(
                sound && (self.length.is_some() || self.error.is_none()),
                |this| {
                    this.child(
                        h_flex()
                            .w(px(420.))
                            .max_w_full()
                            .gap_3()
                            .child(
                                quiet("play", cx)
                                    .icon(if playing {
                                        IconName::Pause
                                    } else {
                                        IconName::Play
                                    })
                                    .tooltip(if playing { "Pause" } else { "Play" })
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.toggle(window, cx)),
                                    ),
                            )
                            .when(self.length.is_some(), |this| {
                                this.child(div().flex_1().min_w_0().child(
                                    Slider::new(&self.slider).accessibility_label("Position"),
                                ))
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(crate::theme::scaled(12.))
                                    .text_color(p.soft)
                                    .child(time),
                            ),
                    )
                },
            )
            .when(!sound, |this| {
                this.child(
                    div()
                        .text_color(p.soft)
                        .child("This kind of file is played by another program."),
                )
            })
            .children(self.error.as_ref().map(|error| {
                div()
                    .text_color(p.red)
                    .child(format!("This file cannot be played: {}", visible(error)))
            }))
            .child(
                quiet("open-outside", cx)
                    .small()
                    .icon(IconName::ExternalLink)
                    .label("Open in another program")
                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn sound_files_are_read_and_others_say_why_not() {
        let mut wav = b"RIFF\x24\x1f\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\0\x1f\0\0".to_vec();
        wav.resize(44 + 7936, 128);
        let path = std::env::temp_dir().join(format!("debil-{}.wav", std::process::id()));
        std::fs::write(&path, wav).unwrap();
        let length = open(&path).unwrap().total_duration().unwrap();
        assert_eq!(length.as_millis(), 992);
        std::fs::write(&path, "no sound").unwrap();
        assert!(open(&path).is_err());
        std::fs::remove_file(path).unwrap();
        assert!(is_media(Path::new("a.MP4")) && !is_media(Path::new("a.ts")));
    }
}
