# Demos

Recorded walk-throughs with a spoken track. Each one is a script of short beats, a Playwright recording that holds each picture for the length of its sentence, and a voice track laid over the video.

| Demo | What it shows | How to record it |
|---|---|---|
| s10: a release broke checkout | From a firing alert to a brief a coding agent can act on, in the s10 console against its mock backend | `s10/services/s10-console/e2e/tour/release-to-agent.tour.spec.ts` (steps below) |
| Guardian weekly report | `guardian-report` on this machine's own data | `demos/guardian-report/record.mjs` (steps in the file) |
| Guardian barriers | The gates holding and warning, in a terminal | `demos/guardian-barriers-mock/run-demo.sh` |

## The voice track (`demos/narrate/narrate.py`)

`synth` makes one clip per beat with OpenAI text-to-speech (voice `cedar`) and writes each clip's length to a durations file. `mux` lays the clips over the video at the offsets the recording wrote. It sends the script's text to api.openai.com and needs `OPENAI_API_KEY`; nothing else leaves the machine. It needs `ffmpeg` and `ffprobe`.

## Recording the s10 tour

```bash
cd s10/services/s10-console
python3 ../../../demos/narrate/narrate.py synth e2e/tour/narration/release-to-agent.json \
  --out tour-results/clips/release-to-agent --durations e2e/tour/narration/durations.json
bunx playwright test -c playwright.tour.config.ts e2e/tour/release-to-agent.tour.spec.ts
python3 ../../../demos/narrate/narrate.py mux tour-results/narration/release-to-agent.timeline.json \
  --clips tour-results/clips/release-to-agent --out tour-results/release-to-agent.mp4
```

`durations.json` is committed, so the tour can be recorded without a key; only a changed sentence needs `synth` again. Without a measured duration a beat is held for 65 ms a character.
