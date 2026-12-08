/* Minimal C bridge to the sherpa-onnx C API.
 *
 * Rust would otherwise need the full config struct tree (six model families,
 * dozens of fields). The shim owns that ABI and exposes only what the worker
 * needs.
 */
#include <string.h>
#include "sherpa-onnx/c-api/c-api.h"

const void *pf_create_tts(const char *model, const char *voices, const char *tokens,
                          const char *data_dir, const char *lexicon, const char *lang,
                          int32_t threads) {
  SherpaOnnxOfflineTtsConfig config;
  memset(&config, 0, sizeof(config));
  config.model.kokoro.model = model;
  config.model.kokoro.voices = voices;
  config.model.kokoro.tokens = tokens;
  config.model.kokoro.data_dir = data_dir;
  config.model.kokoro.lexicon = lexicon;
  config.model.kokoro.lang = lang;
  config.model.kokoro.length_scale = 1.0f;
  config.model.num_threads = threads;
  config.model.provider = "cpu";
  config.max_num_sentences = 1;
  return SherpaOnnxCreateOfflineTts(&config);
}

int32_t pf_sample_rate(const void *tts) {
  return SherpaOnnxOfflineTtsSampleRate((const SherpaOnnxOfflineTts *)tts);
}

int32_t pf_num_speakers(const void *tts) {
  return SherpaOnnxOfflineTtsNumSpeakers((const SherpaOnnxOfflineTts *)tts);
}

void pf_free_tts(const void *tts) {
  SherpaOnnxDestroyOfflineTts((const SherpaOnnxOfflineTts *)tts);
}

typedef int32_t (*pf_callback)(const float *samples, int32_t n, void *arg);

/* Returns the number of samples generated, or -1 on error. */
int32_t pf_generate(const void *tts, const char *text, int32_t sid, float speed,
                    pf_callback cb, void *arg) {
  SherpaOnnxGeneratedAudio *audio =
      SherpaOnnxOfflineTtsGenerateWithCallbackWithArg(
          (const SherpaOnnxOfflineTts *)tts, text, sid, speed,
          (SherpaOnnxGeneratedAudioCallbackWithArg)cb, arg);
  if (!audio) return -1;
  int32_t n = audio->n;
  SherpaOnnxDestroyOfflineTtsGeneratedAudio(audio);
  return n;
}
