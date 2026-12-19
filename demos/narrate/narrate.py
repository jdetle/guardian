#!/usr/bin/env python3
"""Voice track for a recorded demo.

A demo has a script: {"title": "...", "beats": [{"id": "problem", "text": "One sentence."}]}.

  synth  reads the script, asks OpenAI text-to-speech for one clip per beat (voice "cedar"
         unless told otherwise), and writes how long each clip is to a durations file, so
         the recording can hold each picture for exactly as long as its sentence.
  mux    reads the timeline the recording wrote ({"video": "...", "beats": [{"id", "at_ms"}]})
         and lays each clip over the video at its offset, giving one .mp4.

So the order is: synth, record (now paced by the real durations), mux.

synth sends the script's text to api.openai.com and needs OPENAI_API_KEY in the environment.
Nothing else leaves the machine. Clips are kept by a hash of their text, voice and model, so
a second run only pays for sentences that changed. mux needs ffmpeg and ffprobe on PATH.

Python standard library only.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

API = "https://api.openai.com/v1/audio/speech"
MODEL = "gpt-4o-mini-tts"
VOICE = "cedar"
STYLE = ("A developer showing a colleague a tool they use. Calm, clear and unhurried, "
         "at a natural conversational pace. No sales voice.")


def die(message: str) -> "NoReturn":  # noqa: F821
    print(f"narrate: {message}", file=sys.stderr)
    raise SystemExit(1)


def load_script(path: Path) -> list[dict]:
    try:
        beats = json.loads(path.read_text(encoding="utf-8"))["beats"]
    except (OSError, ValueError, KeyError, TypeError) as err:
        die(f"cannot read the script {path}: {err}")
    seen = set()
    for beat in beats:
        if not isinstance(beat, dict) or not str(beat.get("id", "")).replace("-", "").replace("_", "").isalnum():
            die(f"every beat needs an id of letters, digits, - or _ (got {beat!r})")
        if not str(beat.get("text", "")).strip():
            die(f"beat {beat['id']} has no text")
        if beat["id"] in seen:
            die(f"beat id {beat['id']} is used twice")
        seen.add(beat["id"])
    return beats


def clip_ms(path: Path) -> int:
    try:
        out = subprocess.run(
            ["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(path)],
            check=True, capture_output=True, text=True).stdout.strip()
        return round(float(out) * 1000)
    except (OSError, subprocess.CalledProcessError, ValueError) as err:
        die(f"ffprobe could not measure {path}: {err}")


def speak(text: str, voice: str, model: str, style: str, key: str) -> bytes:
    body = json.dumps({"model": model, "voice": voice, "input": text, "instructions": style,
                       "response_format": "mp3"}).encode()
    request = urllib.request.Request(API, data=body, method="POST", headers={
        "Authorization": f"Bearer {key}", "Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(request, timeout=120) as response:
            return response.read()
    except urllib.error.HTTPError as err:
        # The body says why (bad voice, no credit); it never echoes the key.
        die(f"OpenAI answered {err.code}: {err.read(400).decode('utf-8', 'replace')}")
    except (urllib.error.URLError, TimeoutError) as err:
        die(f"could not reach OpenAI: {err}")


def synth(args) -> int:
    script = Path(args.script)
    beats = load_script(script)
    name = args.name or script.stem
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    key = os.environ.get("OPENAI_API_KEY", "")
    durations, made = {}, 0
    for beat in beats:
        digest = hashlib.sha256("\0".join([args.model, args.voice, args.style, beat["text"]]).encode()).hexdigest()[:12]
        clip = out / f"{beat['id']}.mp3"
        stamp = out / f"{beat['id']}.sha"
        if not (clip.is_file() and stamp.is_file() and stamp.read_text().strip() == digest):
            if not key:
                die("OPENAI_API_KEY is not set (needed for the beats that have no clip yet)")
            clip.write_bytes(speak(beat["text"], args.voice, args.model, args.style, key))
            stamp.write_text(digest + "\n")
            made += 1
        durations[beat["id"]] = clip_ms(clip)
    target = Path(args.durations)
    try:
        table = json.loads(target.read_text(encoding="utf-8")) if target.is_file() else {}
    except ValueError:
        table = {}
    table[name] = durations
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(table, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    total = sum(durations.values()) / 1000
    print(f"{name}: {len(beats)} beats, {total:.1f}s of speech, {made} new clip{'' if made == 1 else 's'}; "
          f"durations in {target}")
    return 0


def mux(args) -> int:
    timeline_path = Path(args.timeline)
    try:
        timeline = json.loads(timeline_path.read_text(encoding="utf-8"))
        beats = [(str(b["id"]), int(b["at_ms"])) for b in timeline["beats"]]
    except (OSError, ValueError, KeyError, TypeError) as err:
        die(f"cannot read the timeline {timeline_path}: {err}")
    video = Path(args.video) if args.video else Path(args.root) / str(timeline.get("video") or "")
    if not video.is_file():
        die(f"no video at {video} (pass --video, or --root for the folder the timeline's path starts from)")
    clips = Path(args.clips)
    if not beats:
        die("the timeline has no beats")
    command = ["ffmpeg", "-y", "-loglevel", "error", "-i", str(video)]
    filters, labels, previous_end = [], [], 0
    for index, (beat, at_ms) in enumerate(beats, start=1):
        clip = clips / f"{beat}.mp3"
        if not clip.is_file():
            die(f"no clip for beat {beat} in {clips} (run synth first)")
        if at_ms < previous_end:
            print(f"narrate: warning: beat {beat} starts {previous_end - at_ms} ms before the one before it ends",
                  file=sys.stderr)
        previous_end = at_ms + clip_ms(clip)
        command += ["-i", str(clip)]
        filters.append(f"[{index}:a]adelay={at_ms}:all=1[a{index}]")
        labels.append(f"[a{index}]")
    filters.append(f"{''.join(labels)}amix=inputs={len(labels)}:normalize=0:dropout_transition=0[voice]")
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    command += ["-filter_complex", ";".join(filters), "-map", "0:v", "-map", "[voice]",
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "23", "-pix_fmt", "yuv420p",
                "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart", str(out)]
    try:
        subprocess.run(command, check=True)
    except (OSError, subprocess.CalledProcessError) as err:
        die(f"ffmpeg failed: {err}")
    print(f"{out}: {clip_ms(out) / 1000:.1f}s, {len(beats)} beats")
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(prog="narrate", description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    s = sub.add_parser("synth", help="make one clip per beat and record how long each is")
    s.add_argument("script")
    s.add_argument("--out", required=True, help="folder for the clips")
    s.add_argument("--durations", required=True, help="JSON file to record clip lengths in")
    s.add_argument("--name", help="the demo's name in the durations file (default: the script's file name)")
    s.add_argument("--voice", default=VOICE)
    s.add_argument("--model", default=MODEL)
    s.add_argument("--style", default=STYLE, help="how the voice should speak")
    s.set_defaults(run=synth)
    m = sub.add_parser("mux", help="lay the clips over the recorded video")
    m.add_argument("timeline")
    m.add_argument("--clips", required=True)
    m.add_argument("--out", required=True)
    m.add_argument("--video", help="the recording (default: the timeline's own path, under --root)")
    m.add_argument("--root", default=".", help="folder the timeline's video path is relative to")
    m.set_defaults(run=mux)
    args = parser.parse_args(argv)
    return args.run(args)


if __name__ == "__main__":
    sys.exit(main())
