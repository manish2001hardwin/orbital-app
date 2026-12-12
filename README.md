# ORBITAL

Real-time interview copilot for Windows. It listens to the interviewer, understands each question, and gives you short, simple bullet points to say — written from **your resume and the job description**.

Tauri 2 + Rust (small and fast) · offline speech recognition · works with Anthropic, OpenAI, Gemini, Groq, Cerebras and OpenRouter.

## Get the app (GitHub Actions)

1. Create a new **empty** GitHub repository and push this folder to the `main` branch.
2. Open the repo → **Actions** → *Build ORBITAL (Windows installer)* → wait about 15–25 minutes the first time.
3. Open the finished run → **Artifacts** → download `ORBITAL-windows-x64-installer` → unzip → run the `.exe`.

To publish a downloadable release instead, push a tag: `git tag v0.2.0 && git push --tags`.

The workflow does more than build: it runs all tests, decodes real speech with the bundled model, and then **installs the finished installer and runs it headless** (`orbital --selftest`) to prove the speech engine and model were packaged correctly. If that fails, the run fails — you never get a broken installer by surprise.

The installer is unsigned, so Windows SmartScreen asks "More info → Run anyway" the first time.

## First run (2 minutes)

1. **Setup → AI keys.** For each provider you use, press **Get key ↗** (opens the provider's key page in your browser), copy the key, and paste it. ORBITAL checks the key and lists the provider's models straight away — new models appear by themselves later. Pick a model and you are ready.
2. **Setup → Resume & JD.** Upload your resume and the job description (PDF, DOCX, TXT) or paste the text, then **Save**.
3. That's it. ORBITAL starts listening to the interviewer when it opens. There is nothing to switch on.

Use **Setup → Check** before an interview: it shows the audio device and a live level meter (play any video), the speech engine status, the last sentence heard, and a screenshot test.

## What it does for you

- **Hears only the interviewer** (what your speakers play, via Windows loopback). Your microphone is never used.
- **Answers by itself** when the interviewer asks a question. No button needed.
- **Always the same answer style:** 3–5 short bullets, simple everyday words, first bullet is the direct answer. Each answer shows **From your resume** chips so you can spot a wrong claim at once.
- **Screenshot** button (or **Ctrl+Shift+S**) reads a question on your screen — coding problems, multiple choice, anything — with a vision model and answers it.
- **Model picker on the main screen** lists every model of every connected provider.
- **Automatic failover.** If a provider hits its limit, runs out of credit, rejects the key, errors or is slow (no first word in 6 s), the same question is sent to the next connected provider. You only see a small notice. A failing provider is parked for a while so later questions go straight to a healthy one.
- **Hide** turns the window into a small orbit ball. Click the ball to open again. Drag it anywhere. New answers make it glow; notices appear next to it.
- The window is hidden from screen capture and has no taskbar icon. The mouse cursor stays a plain arrow over every button.
- ORBITAL never speaks. It only shows text.

## Hotkeys

| Keys | Action |
|---|---|
| Ctrl+Shift+Space | Hide to the ball / open again |
| Ctrl+Shift+Enter | What to answer? |
| Ctrl+Shift+S | Screenshot answer |
| Ctrl+Shift+X | Click-through on / off |

Everything can also be done with the mouse.

## Speed and size

- Speech recognition runs **offline on your CPU** (NVIDIA Parakeet 110M, int8, about 126 MB, bundled in the installer). No request limits, no outages, nothing leaves your PC. On a modest CPU core it decodes a 7-second sentence in about a third of a second. It only works while someone is talking.
- Answers stream word by word. The connection to the AI provider is kept warm; for Claude the resume and job description are cached between questions.
- Screenshots are downscaled to 1568 px and sent as JPEG, so uploads are small and fast.
- Idle ORBITAL uses almost no CPU.

## Privacy

Your resume, settings and keys stay on your PC. API keys are kept in **Windows Credential Manager**. Audio is processed locally and never uploaded. Question text, your resume/JD and screenshots go only to the AI providers you connect.

## Develop

```bash
./scripts/fetch-model.sh          # (Windows: ./scripts/fetch-model.ps1 and ./scripts/fetch-sherpa.ps1)
npm install
npm run tauri dev                 # run the app
npm test                          # UI tests (mocked backend)
cargo test --manifest-path src-tauri/Cargo.toml   # Rust tests (set ORBITAL_STT_MODEL to run the speech test)
```

Needs Node 20+, Rust stable and the Tauri prerequisites for your OS. On Windows run `./scripts/fetch-sherpa.ps1` once to get the speech-engine DLLs (on Linux/macOS set `ORBITAL_SHERPA_LIB` to a sherpa-onnx v1.12.9 `lib` folder).

## Honest limits

- Windows only for now (listening and screenshots use Windows APIs).
- ORBITAL hears the **default** Windows output device. If the interview app plays through a different device, set that device as the default.
- Hiding from screen capture works against software screen sharing. It cannot hide anything from a camera pointed at your screen, and proctoring software can do its own checks.
- The speech model is English-focused. Clear audio works best.
- Many employers and interview platforms prohibit AI help. Follow the rules of every interview you take.
