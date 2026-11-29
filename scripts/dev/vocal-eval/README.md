Test tracks for the lyrics word timing (`src/vocals.rs`): generated speech with known
word times over a backing track. Needs espeak-ng, ffmpeg and numpy.

```sh
D=/some/scratch/dir; mkdir -p $D/gen
python3 beat.py $D/beat96.wav 96 1 1                       # out bpm seed lead-synth-level
python3 speech.py $D/gen/clean.wav $D/beat96.wav 1 0        # out backing seed backing-gain (0 = none)
python3 speech.py $D/gen/beat96_eq.wav $D/beat96.wav 4 1.0  # 1.0 = backing as loud as the voice
RESONANCE_VOCAL_EVAL=$D/gen cargo test --release eval -- --nocapture
```

Use a backing without vocals (like `beat.py`'s): a song with its own singing makes a
second voice the aligner can't tell apart from the "lyrics".
