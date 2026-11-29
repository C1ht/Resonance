import json, subprocess, sys, wave, random, os
import numpy as np
out = sys.argv[1]; backing = sys.argv[2]; seed = int(sys.argv[3]); gain = float(sys.argv[4])
random.seed(seed); np.random.seed(seed)
SR = 44100
lines = [
 "Hold the lantern up against the rain tonight",
 "Every little thing you said is ringing in my head",
 "We were running through the city lights",
 "And I never knew the reason why",
 "Take me back to where the river meets the sea",
 "Somebody told me that the summer never ends",
 "I can feel it in the air",
 "Don't you let me go, don't you let me go",
 "Underneath the silver moon we danced until the morning came",
 "Nothing ever stays the same",
 "Call my name and I will be there",
 "All the broken promises are fading into gray",
]
cache = os.path.join(os.path.dirname(out), "words"); os.makedirs(cache, exist_ok=True)
def word_audio(w, speed, pitch):
    key = f"{w}_{speed}_{pitch}".replace("'", "")
    p = os.path.join(cache, key + ".wav")
    if not os.path.exists(p):
        subprocess.run(["espeak-ng", "-s", str(speed), "-p", str(pitch), "-w", p, w], check=True)
    with wave.open(p) as f:
        sr = f.getframerate(); a = np.frombuffer(f.readframes(f.getnframes()), dtype=np.int16).astype(np.float32) / 32768
    # resample to 44.1k (linear)
    n = int(len(a) * SR / sr); a = np.interp(np.linspace(0, len(a) - 1, n), np.arange(len(a)), a)
    env = np.abs(a); thr = env.max() * 0.05
    idx = np.where(env > thr)[0]
    return a[idx[0]:idx[-1] + 1]
# backing
bk = subprocess.run(["ffmpeg", "-v", "error", "-i", backing, "-f", "f32le", "-ac", "2", "-ar", str(SR), "-"], capture_output=True, check=True).stdout
bk = np.frombuffer(bk, dtype=np.float32).reshape(-1, 2)
t = 4.0
voice = np.zeros(int(SR * 140))
truth = []
for li, text in enumerate(lines * 2):
    words = text.split(" ")
    speed = random.choice([150, 170, 190]); pitch = random.choice([35, 50, 65])
    lw = []
    for k, w in enumerate(words):
        a = word_audio(w, speed, pitch)
        # stretch some words (sung holds), esp. the last one
        if k == len(words) - 1 or random.random() < 0.15:
            f = random.uniform(1.3, 2.2)
            n = int(len(a) * f); a = np.interp(np.linspace(0, len(a) - 1, n), np.arange(len(a)), a)
        s = int(t * SR)
        voice[s:s + len(a)] += a
        lw.append({"text": w + (" " if k + 1 < len(words) else ""), "start": t * 1000, "end": (t + len(a) / SR) * 1000})
        t += len(a) / SR + random.uniform(0.02, 0.12)
    stamp = lw[0]["start"] + random.uniform(-150, 200)
    truth.append({"start": stamp, "words": lw})
    t += random.uniform(0.4, 2.5)
    if t > 130: break
n = int(t * SR) + SR
voice = voice[:n]
b = bk[:n] if len(bk) >= n else np.tile(bk, (n // len(bk) + 1, 1))[:n]
rv = np.sqrt(np.mean(voice[voice != 0] ** 2)); rb = np.sqrt(np.mean(b ** 2)) + 1e-9
mix = b * (rv / rb) / gain if gain > 0 else np.zeros_like(b)
mix[:, 0] += voice; mix[:, 1] += voice
mix /= np.abs(mix).max() * 1.05
with wave.open(out, "wb") as f:
    f.setnchannels(2); f.setsampwidth(2); f.setframerate(SR)
    f.writeframes((mix * 32767).astype(np.int16).tobytes())
json.dump(truth, open(out.replace(".wav", ".json"), "w"))
print(out, len(truth), "lines", round(t, 1), "s")
