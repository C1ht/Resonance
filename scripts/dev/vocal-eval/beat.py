import numpy as np, wave, sys
out=sys.argv[1]; bpm=float(sys.argv[2]); seed=int(sys.argv[3]); lead=float(sys.argv[4])
rng=np.random.default_rng(seed)
SR=44100; dur=150; n=SR*dur
L=np.zeros(n); R=np.zeros(n)
beat=60/bpm; bar=4*beat
def add(sig, t, pan=0.0, g=1.0):
    s=int(t*SR); e=min(n, s+len(sig))
    if s>=n: return
    l=np.cos((pan+1)*np.pi/4); r=np.sin((pan+1)*np.pi/4)
    L[s:e]+=sig[:e-s]*g*l*1.414; R[s:e]+=sig[:e-s]*g*r*1.414
def env(len_s, a=0.005, d=0.2):
    t=np.arange(int(len_s*SR))/SR
    return np.minimum(1, t/a)*np.exp(-t/d)
def kick():
    t=np.arange(int(0.4*SR))/SR; f=50+100*np.exp(-t/0.03)
    return np.sin(2*np.pi*np.cumsum(f)/SR)*np.exp(-t/0.15)
def snare():
    t=np.arange(int(0.25*SR))/SR
    return (rng.standard_normal(len(t))*0.6+np.sin(2*np.pi*190*t)*0.5)*np.exp(-t/0.07)
def hat():
    x=rng.standard_normal(int(0.06*SR)); x=np.diff(x,prepend=0)
    return x*np.exp(-np.arange(len(x))/SR/0.015)*0.3
def tone(freq, len_s, harmonics=6, d=0.6, detune=0.0):
    t=np.arange(int(len_s*SR))/SR
    s=sum(np.sin(2*np.pi*freq*(1+detune)*h*t)/h for h in range(1,harmonics+1))
    return s*env(len_s,0.01,d)
prog=[[57,60,64],[53,57,60],[48,52,55],[55,59,62]]
mtof=lambda m:440*2**((m-69)/12)
t=0; b=0
while t<dur:
    ch=prog[b%4]; fill=(b%8==7)
    for k in range(4):
        tb=t+k*beat
        if k in (0,2) or (fill and k==3): add(kick(), tb, 0, 0.9)
        if k in (1,3): add(snare(), tb, 0, 0.5)
        for h in range(2): add(hat(), tb+h*beat/2, 0.5, 0.5)
        if fill: add(snare(), tb+beat/2, 0, 0.3)
        # bass 8ths
        for h in range(2): add(tone(mtof(ch[0]-24), beat/2*0.95, 4, 0.15), tb+h*beat/2, 0, 0.35)
    for m in ch:
        add(tone(mtof(m), bar, 5, 1.5, 0.003), t, -0.6, 0.12)
        add(tone(mtof(m), bar, 5, 1.5, -0.003), t, 0.6, 0.12)
    if lead>0:
        arp=[ch[0]+12, ch[1]+12, ch[2]+12, ch[1]+12]
        for k in range(8):
            add(tone(mtof(arp[k%4]), beat/2, 4, 0.12), t+k*beat/2, 0.1, 0.15*lead)
    t+=bar; b+=1
m=np.stack([L,R],1); m/=np.abs(m).max()*1.05
with wave.open(out,'wb') as f:
    f.setnchannels(2); f.setsampwidth(2); f.setframerate(SR); f.writeframes((m*32767).astype(np.int16).tobytes())
print(out)
