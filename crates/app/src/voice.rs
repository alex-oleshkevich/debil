//! Voice input: speech becomes text on this computer, with Whisper. Microphone, button and waveform come from the kit.

use crate::model::Model;
use crate::theme::palette;
use crate::ui::*;
use anyhow::{Context as _, Result, anyhow, ensure};
use debil_core::speech::{self, EXACT, FAST, SpeechModel};
use gpui_kit::assets::IconName;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::speech::{
    RecognitionSession, SpeechButton, SpeechError, SpeechRecognizer, SpeechSink, SpeechState,
};
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, convert_integer_to_float_audio};

/// A long dictation takes its time on a slow computer; Escape ends the wait.
const PATIENCE: Duration = Duration::from_secs(600);
/// Quieter than this is a microphone that is off. Whisper makes up words when it hears nothing.
const SILENCE: i16 = 200;
/// Whisper gets no faster with more.
const THREADS: usize = 8;
const RATE: usize = 16_000;
/// How much speech tells the language.
const TASTE: usize = 4 * RATE;

type Language = Option<&'static str>;

/// The one microphone is used by one message box at a time.
#[derive(Default)]
struct Listening(Option<WeakEntity<SpeechState>>);

impl Global for Listening {}

pub fn listener(cx: &mut App) -> Entity<SpeechState> {
    cx.new(|cx| {
        SpeechState::new(cx)
            .system_fallback(false)
            .recognizer(Whisper)
            .stop_timeout(PATIENCE)
    })
}

/// This message box listens now, and no other.
pub fn started(state: &Entity<SpeechState>, cx: &mut App) {
    let last = cx.default_global::<Listening>().0.clone();
    if last.as_ref() != Some(&state.downgrade()) {
        hush(cx);
        cx.set_global(Listening(Some(state.downgrade())));
    }
}

/// Turns the microphone off when its message box leaves the screen. What was said still gets there.
pub fn hush(cx: &mut App) {
    let last = cx.default_global::<Listening>().0.clone();
    if let Some(state) = last.and_then(|state| state.upgrade()) {
        state.update(cx, |state, cx| state.stop(cx));
    }
}

struct Whisper;

struct Dictation {
    samples: Vec<i16>,
    /// Where the first word begins.
    begins: Option<usize>,
    /// Loads, and finds out the language, while the person speaks.
    model: Option<Task<Result<(WhisperContext, Language)>>>,
    is_tasted: bool,
    sink: SpeechSink,
    cancelled: Arc<AtomicBool>,
}

impl SpeechRecognizer for Whisper {
    fn start(
        &self,
        sink: SpeechSink,
        cx: &mut App,
    ) -> Result<Box<dyn RecognitionSession>, SpeechError> {
        let model = speech::installed()
            .ok_or_else(|| SpeechError::recognizer(anyhow!("the speech model is missing")))?;
        let model = cx.background_spawn(async move {
            // It writes pages of numbers to the terminal otherwise.
            whisper_rs::install_logging_hooks();
            let model = WhisperContext::new_with_params(model.path(), Default::default());
            Ok((model.context("the speech model could not be loaded")?, None))
        });
        sink.ready(cx);
        Ok(Box::new(Dictation {
            samples: vec![],
            begins: None,
            is_tasted: false,
            model: Some(model),
            sink,
            cancelled: Arc::default(),
        }))
    }
}

impl RecognitionSession for Dictation {
    fn push_audio(&mut self, samples: &[i16], cx: &mut App) {
        let old = self.samples.len();
        self.samples.extend_from_slice(samples);
        if self.begins.is_none() {
            self.begins = samples.iter().position(is_loud).map(|at| old + at);
        }
        let Some(begin) = self.begins else { return };
        if self.is_tasted || self.samples.len() < begin + TASTE {
            return;
        }
        self.is_tasted = true;
        if let Some(model) = self.model.take() {
            let taste = self.samples[begin..].to_vec();
            self.model = Some(cx.background_spawn(async move {
                let (model, _) = model.await?;
                let language = language(&model, &taste).ok();
                Ok((model, language))
            }));
        }
    }

    fn finish(&mut self, cx: &mut App) {
        let Some(model) = self.model.take() else {
            return;
        };
        let samples = std::mem::take(&mut self.samples);
        let (sink, cancelled) = (self.sink.clone(), self.cancelled.clone());
        let text = cx.background_spawn(async move {
            let (model, language) = model.await?;
            recognize(&model, language, &samples, cancelled)
        });
        cx.spawn(async move |cx| {
            let text = text.await;
            cx.update(|cx| match text {
                Ok(text) => {
                    sink.phrase(text, cx);
                    sink.finish(cx);
                }
                Err(error) => sink.error(SpeechError::recognizer(error), cx),
            });
        })
        .detach();
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn is_loud(sample: &i16) -> bool {
    sample.saturating_abs() > SILENCE
}

fn threads() -> usize {
    let all = std::thread::available_parallelism().map_or(4, |n| n.get());
    all.min(THREADS)
}

fn floats(samples: &[i16]) -> Result<Vec<f32>> {
    let mut audio = vec![0.; samples.len()];
    convert_integer_to_float_audio(samples, &mut audio)?;
    Ok(audio)
}

fn language(model: &WhisperContext, samples: &[i16]) -> Result<&'static str> {
    let mut state = model.create_state()?;
    state.pcm_to_mel(&floats(samples)?, threads())?;
    let (id, _) = state.lang_detect(0, threads())?;
    whisper_rs::get_lang_str(id).context("unknown language")
}

/// Without a language Whisper listens twice, first for the language.
fn recognize(
    model: &WhisperContext,
    language: Language,
    samples: &[i16],
    cancelled: Arc<AtomicBool>,
) -> Result<String> {
    ensure!(samples.iter().any(is_loud), "The microphone was silent.");
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 5 });
    params.set_n_threads(threads() as i32);
    params.set_language(language);
    params.set_suppress_nst(true);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    // Only a boxed closure is safe here: whisper-rs 0.16 mixes up the types of any other.
    let abort: Box<dyn FnMut() -> bool> = Box::new(move || cancelled.load(Ordering::Relaxed));
    params.set_abort_callback_safe(abort);
    let mut state = model.create_state()?;
    state.full(params, &floats(samples)?)?;
    let text: String = state.as_iter().map(|part| part.to_string()).collect();
    Ok(text.trim().to_owned())
}

/// An error in words for the person who spoke.
pub fn explain(error: &SpeechError) -> String {
    match error {
        SpeechError::Recognizer(error) => format!("{error:#}"),
        SpeechError::NoInputDevice => "No microphone was found.".into(),
        // The sound library says this also if there never was one.
        SpeechError::Input(error) if format!("{error:#}").contains("no longer available") => {
            "No microphone was found.".into()
        }
        SpeechError::Input(error) => format!("The microphone could not be used: {error:#}"),
        other => format!("Voice input: {other}"),
    }
}

/// The microphone of a message box, or what stands in its place until there is a speech model.
pub fn button(state: &Entity<SpeechState>, model: &Entity<Model>, cx: &App) -> AnyElement {
    if let Some(share) = model.read(cx).speech_share() {
        let text = format!("Speech model: {share:.0} % downloaded. Click to cancel.");
        let model = model.clone();
        return quiet("speech-download", cx)
            .child(
                ProgressCircle::new("speech-share")
                    .value(share.max(2.))
                    .size(px(16.)),
            )
            .tooltip(text.clone())
            .accessibility_label(text)
            .on_click(move |_, _, cx| model.update(cx, |model, cx| model.stop_speech(cx)))
            .into_any_element();
    }
    if model.read(cx).speech.is_some() {
        return SpeechButton::new(state).small().into_any_element();
    }
    let model = model.clone();
    quiet("speech-setup", cx)
        .icon(IconName::Mic)
        .tooltip("Voice input")
        .accessibility_label("Voice input")
        .on_click(move |_, window, cx| set_up(&model, window, cx))
        .into_any_element()
}

/// Asks before it downloads anything.
pub fn set_up(model: &Entity<Model>, window: &mut Window, cx: &mut App) {
    let model = model.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let choice = |which: &'static SpeechModel, title: &'static str, text: &'static str| {
            let (model, p) = (model.clone(), palette(cx));
            h_flex()
                .gap_4()
                .py_3()
                .border_t_1()
                .border_color(p.line)
                .child(
                    v_flex().flex_1().min_w_0().child(title).child(
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .text_color(p.soft)
                            .child(format!("{}. {text}", which.name)),
                    ),
                )
                .child(
                    quiet(which.file, cx)
                        .icon(IconName::Download)
                        .label(format!("{} MB", which.megabytes()))
                        .accessibility_label(format!("Download {}", which.name))
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            model.update(cx, |model, cx| model.get_speech(which, cx));
                        }),
                )
        };
        dialog
            .title("Voice input")
            .w(px(480.))
            .on_ok(|_, _, _| false)
            .child(
                v_flex()
                    .gap_3()
                    .text_sm()
                    .child(
                        "What you say becomes text on this computer and is sent nowhere. That needs a speech model, \
                         downloaded once from huggingface.co.",
                    )
                    .child(
                        v_flex()
                            .child(choice(&FAST, "Fast", "Good for clear speech."))
                            .child(choice(
                                &EXACT,
                                "Exact",
                                "Better with names, accents and languages other than English, but slower.",
                            )),
                    ),
            )
    });
}
