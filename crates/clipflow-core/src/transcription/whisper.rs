//! whisper.cpp backend (via `whisper-rs`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

use super::{EngineFactory, Segment, TranscribeOptions, TranscriptionEngine, Word};
use crate::hardware::InferenceBackend;
use crate::{CoreError, Result};

pub struct WhisperFactory;

unsafe extern "C" fn abort_trampoline(user_data: *mut std::ffi::c_void) -> bool {
    if user_data.is_null() {
        return false;
    }
    (*(user_data as *const AtomicBool)).load(Ordering::Relaxed)
}

static LOG_HOOK: Once = Once::new();

impl EngineFactory for WhisperFactory {
    fn create(&self, model_path: &Path, backend: InferenceBackend) -> Result<Box<dyn TranscriptionEngine>> {
        // Route whisper.cpp / ggml logging through `log` instead of stderr.
        LOG_HOOK.call_once(whisper_rs::install_logging_hooks);
        let use_gpu = backend != InferenceBackend::Cpu;
        if use_gpu && !backend.compiled_in() {
            return Err(CoreError::Gpu(format!("{} support not compiled into this build", backend.label())));
        }
        let mut params = WhisperContextParameters::default();
        params.use_gpu(use_gpu);
        // Flash attention lowers VRAM use and is supported by the GPU backends.
        params.flash_attn(use_gpu);
        let ctx = WhisperContext::new_with_params(model_path, params).map_err(|e| {
            if use_gpu {
                CoreError::Gpu(e.to_string())
            } else {
                CoreError::Model(e.to_string())
            }
        })?;
        let state = ctx.create_state().map_err(|e| CoreError::Model(e.to_string()))?;
        let eot = ctx.token_eot();
        Ok(Box::new(WhisperEngine { _ctx: ctx, state, backend, eot }))
    }
}

pub struct WhisperEngine {
    // The context must outlive the state.
    _ctx: WhisperContext,
    state: WhisperState,
    backend: InferenceBackend,
    /// Token ids ≥ this are special (timestamps, language, …).
    eot: i32,
}

impl TranscriptionEngine for WhisperEngine {
    fn backend(&self) -> InferenceBackend {
        self.backend
    }

    fn transcribe(&mut self, pcm: &[f32], opts: &TranscribeOptions, cancel: &Arc<AtomicBool>) -> Result<Vec<Segment>> {
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        p.set_n_threads(opts.threads.max(1) as i32);
        p.set_language(opts.language.as_deref());
        p.set_translate(false);
        // Chunks are independent; carrying text context across them tends to
        // propagate hallucinations, so each chunk starts clean.
        p.set_no_context(true);
        p.set_print_special(false);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_timestamps(false);
        p.set_suppress_blank(true);
        // Per-token timing → word timestamps for captions.
        p.set_token_timestamps(true);
        if let Some(prompt) = &opts.initial_prompt {
            p.set_initial_prompt(prompt);
        }
        // Cooperative cancellation inside whisper.cpp. (whisper-rs'
        // `set_abort_callback_safe` mis-casts its boxed closure, so we pass the
        // flag pointer directly; `cancel` outlives the `full()` call below.)
        unsafe {
            p.set_abort_callback(Some(abort_trampoline));
            p.set_abort_callback_user_data(Arc::as_ptr(cancel) as *mut std::ffi::c_void);
        }

        let r = self.state.full(p, pcm);
        if cancel.load(Ordering::Relaxed) {
            return Err(CoreError::Cancelled);
        }
        r.map_err(|e| {
            if self.backend == InferenceBackend::Cpu {
                CoreError::Inference(e.to_string())
            } else {
                CoreError::Gpu(e.to_string())
            }
        })?;

        let mut out = Vec::new();
        for seg in self.state.as_iter() {
            let text = seg.to_str_lossy().map(|s| s.trim().to_string()).unwrap_or_default();
            if text.is_empty() {
                continue;
            }
            let n = seg.n_tokens();
            let mut psum = 0.0f32;
            let mut pc = 0;
            // Tokens → words. A token starting with a space begins a new word;
            // bytes are joined before decoding so split UTF-8 (ľ, š, ô) survives.
            let mut words: Vec<Word> = Vec::new();
            let mut cur: Option<(Vec<u8>, f64, f64, f32, u32)> = None;
            let flush = |cur: &mut Option<(Vec<u8>, f64, f64, f32, u32)>, words: &mut Vec<Word>| {
                if let Some((bytes, s0, s1, p, k)) = cur.take() {
                    let text = String::from_utf8_lossy(&bytes).trim().to_string();
                    if !text.is_empty() {
                        words.push(Word { start_s: s0, end_s: s1.max(s0), text, probability: p / k.max(1) as f32 });
                    }
                }
            };
            for i in 0..n {
                let Some(t) = seg.get_token(i) else { continue };
                let data = t.token_data();
                if data.id >= self.eot {
                    continue;
                }
                psum += t.token_probability();
                pc += 1;
                let Ok(bytes) = t.to_bytes() else { continue };
                let (t0, t1) = (data.t0 as f64 / 100.0, data.t1 as f64 / 100.0);
                let starts_word = bytes.first() == Some(&b' ');
                match cur.as_mut() {
                    Some((b, _, e, p, k)) if !starts_word => {
                        b.extend_from_slice(bytes);
                        *e = t1;
                        *p += data.p;
                        *k += 1;
                    }
                    _ => {
                        flush(&mut cur, &mut words);
                        cur = Some((bytes.to_vec(), t0, t1, data.p, 1));
                    }
                }
            }
            flush(&mut cur, &mut words);
            out.push(Segment {
                // whisper timestamps are in 10 ms units
                start_s: seg.start_timestamp() as f64 / 100.0,
                end_s: seg.end_timestamp() as f64 / 100.0,
                text,
                confidence: (pc > 0).then(|| psum / pc as f32),
                speaker: None,
                words,
            });
        }
        Ok(out)
    }
}
