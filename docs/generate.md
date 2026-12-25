# Pictures, video, voices, songs and sounds with Higgsfield

VeeCut can make pictures, video, voice-overs, songs and sounds with your own Higgsfield account. It is optional and off until you connect it. **Every job uses credits from your plan, even on an unlimited plan, and you see the price first.** VeeCut's own voices, music and sounds stay free.

## Connect Higgsfield

Install the [official Higgsfield CLI](https://higgsfield.ai/cli) yourself, for example with `npm install -g @higgsfield/cli`. VeeCut never runs an installer. Then press **Connect** on the Higgsfield card in Studio's **Connections**, or run `veecut connect higgsfield` in a terminal. Sign-in opens Higgsfield's consent page in your browser.

VeeCut never sees your Higgsfield password or token; the official CLI keeps your sign-in. Once it is connected, `veecut connect` and `veecut doctor` show readiness, plan and credits without your email. `veecut connect higgsfield --json` only checks status; `--login` forces sign-in again when used without `--json`. `veecut disconnect higgsfield` stops VeeCut using it, and you stay signed in to Higgsfield.

## Make a picture or video in Studio

Open **Media > Generate**. Choose Picture or Video, describe it and press **See the price**. The button then says it, such as **Make it, 4 credits**. Nothing is made before you press that, and any change to the form needs a new price.

- **Model** and **Shape** are menus; the shape is that of your video until you choose another. Video has a length and, where the model offers it, a cheaper draft.
- **Start picture** takes this frame, a picture from Files or a file. You can also drop one on the form. **Higgsfield gets it even when you only ask for the price.**
- The gear has how much you spend at most each time and each day, what you used today and the way to your account. Changed limits are saved when you close it.
- **Stop** stops waiting, not the job at Higgsfield. It stays under **Recent**, also after you reopen Studio. Press a card there to look again, or to see a finished one in Files.
- Results open in Files with the new card selected and scrolled into view, an AI-generated badge and their prompt on hover, ready to drag or **Add at playhead**.
- Export reminds you to label realistic AI content.

## Voices, songs and sounds in Studio

- **Audio > AI voice** lists the voices of your account under **Higgsfield**, after the free ones. Choose one, press **See the price**, then **Read it, 0.3 credits**. They read every language the free voices do, and get numbers and prices written out as words. Higgsfield gives no samples, and VeeCut never spends credits on one, so try a voice on a short sentence first.
- **Audio > Music > Make a song** and **Audio > Sounds > Make a sound** open a small form: what it should be, how long, and for a song **No singing**, which is on. A song is as long as your video unless you change that, and plays under the whole edit. A sound goes in at the playhead. You can go on editing meanwhile, and one Undo takes it out.
- **Stop** and closing VeeCut stop the waiting, not the job. It is paid for, so the end of the list then offers **Look again**, or **Add it** when it is finished.
- On the first screen, choose one of these voices for a script. VeeCut asks with the price before it reads.
- Typing "make a song about my cat", "gawa ka ng kanta tungkol sa pusa ko" or "use a Higgsfield voice" opens the form with your words in it. Typing never spends anything.

The same words in the same voice are paid once. VeeCut keeps the recording in `~/.veecut/higgsfield-voices`, and only a paragraph you changed costs something again.

## Make one in the terminal

```sh
veecut generate models --image --json
veecut generate models --video
veecut generate picture --prompt "A paper boat crossing a puddle" --cost
veecut generate picture --prompt "A paper boat crossing a puddle" -p my-edit
veecut generate video --prompt "Slow push toward a paper boat" --param duration=5 --add --at 8 -p my-edit
veecut generate kling3_0_turbo --prompt "Rain on a city window" --cost
veecut generate song --prompt "Calm guitar for a rainy morning" --param duration=20 --add
veecut generate sound --prompt "A heavy wooden door creaks open" --param duration=2 --add --at 4
veecut generate models --audio
veecut voices
veecut say "Kumusta kayong lahat!" --voice higgsfield:Bella --cost
veecut say "Kumusta kayong lahat!" --voice higgsfield:Bella --captions
veecut edit --script inbox/script.txt --voice higgsfield:Bella
veecut generate jobs --json
veecut generate wait JOB_ID -p my-edit --add --at 8
```

`picture` defaults to `gpt_image_2_6`; `video` uses `seedance_2_5` with draft mode, 5 seconds and 720p. The project supplies the picture shape when the model supports it. `song` uses `elevenlabs_music_v2_5`, as long as the edit (3 seconds to 10 minutes) and without singing; `--param force_instrumental=false` lets somebody sing and `--param lyrics="…"` says what. `sound` uses `mirelo_text_to_sfx_2`, 3 seconds. Voices come from `text2speech_v2` with ElevenLabs behind it. Use any listed model ID in place of these words, and repeat `--param NAME=VALUE` for its settings. `--image PATH` supplies a local starting picture or video. **Higgsfield uploads that file, including for `--cost`.** The Seedance default switches to reference mode when you supply it.

Every generation gets a price first. `--cost` returns the quote without creating a job and works outside a workspace. To generate, confirm the quoted credits in a terminal, or pass `--yes` to accept the quote without prompting. A noninteractive command without `--yes` cannot spend credits. `--json` formats the result but does not grant consent. VeeCut refuses a changed price or a job over either configured limit.

What it cost on 2026-12-11 (Ultra plan; prices change, so `--cost` is the source):

- a picture with the default model: 0.75 credits
- a 5-second draft video: 15 credits (480x854); a full 720p one: 35
- a 22-second explainer with six generated pictures: 4.5 credits and about two minutes

And on 2026-12-25:

- a voice-over: 0.15 credits for every 50 characters, so about 2.7 for a minute of speech
- a song: 2.9 credits for 20 seconds, 8.7 for a minute
- a sound: about 0.5 credits a second

## Fill missing pictures in an edit

```sh
veecut edit inbox/narration.m4a --kind explainer --generate-pictures --motion glide --no-render
veecut edit --kind promo --music inbox/music.m4a --copy inbox/copy.txt --generate-pictures
veecut edit inbox/song.m4a --kind music-video --copy inbox/lyrics.lrc --generate-pictures
veecut edit inbox/take.mp4 --kind documentary --generate-pictures
```

Add `--picture-style "paper collage"` to choose the picture style.

- Explainer uses one picture per narration sentence or spoken phrase, after supplied visuals each cover one sentence.
- Promo makes one per copy line, only when there is no footage.
- Music-video uses lyric lines or musical sections when there is no footage.
- Documentary searches free footage first and generates only missing lines.

VeeCut animates the stills itself. Failed pictures leave the recipe's caption or speaker fallback, with the affected line in review; later pictures keep their original times.

Before any jobs start, VeeCut prints the picture count, total credits, balance and allowance left today. Confirm in the terminal, or pass `--yes` to accept that quote without prompting. The total must fit the daily limit, and each picture must fit the per-job limit.

This feature sends script text to Higgsfield, not narration audio or local pictures. Your configured transcription provider still applies. Review factual illustrations and label realistic AI content when publishing.

On Studio's first screen, open the sliders icon to see an estimate for the pictures that are missing, and turn on **Make pictures with Higgsfield** to accept it. Spending is capped at 1.5 times that estimate, within your limits and balance. If the actual quote exceeds the cap, the edit stops before generating pictures.

## Limits, and what agents may spend

```toml
# ~/.veecut/config.toml (or $VEECUT_HOME/config.toml)
[higgsfield]
max_credits_per_job = 40
max_credits_per_day = 200
agents_may_spend = false   # true lets agents create paid jobs within these limits
```

The daily limit covers the last 24 hours across VeeCut workspaces. A long script is read in pieces: the limit for one job counts for each piece, the daily limit for all of them, and you agree to the total before the first.

Until you connect Higgsfield, an agent cannot use it at all. After that an agent can check a price, but it cannot create a paid job, through MCP, `veecut generate`, `veecut say` or `edit`, until you turn on **Agents may spend credits** on the Higgsfield card in Connections or set `agents_may_spend = true`. Nothing proves to VeeCut that you approved the price an agent repeats. A start picture or video that an agent sends must be inside the workspace. This covers agents that VeeCut starts and agents that use its MCP tools; see [what an agent may do](agents.md#what-an-agent-gets-and-may-do) for one you start yourself.

## Where results go

Generation requires an existing workspace. Files download to `footage/` with Higgsfield provenance and an AI-generated credit line, then import into the selected project. As with other project commands, `-p` chooses a slug, folder or `project.json`; without it VeeCut uses the most recently changed project. Without any project the file stays in `footage/`; VeeCut never creates an edit for you.

`--add` also places the result: a picture or video on B-roll at `--at` or the end, a song under the whole edit in place of its music, a sound at `--at` or the start. It requires a project before spending. Omit `--add` to import without changing the timeline.

## Using the result in videos you publish

This is what Higgsfield's [terms](https://higgsfield.ai/terms-of-use-agreement) said on 2026-12-16; read them yourself before you count on it. Higgsfield does not claim what you make and does not restrict commercial use of it. Other people can get a similar result. You may not say that a person made it, and you have to disclose AI content where the law asks for that. The company behind a model can add rules of its own. For songs and voices that is ElevenLabs, with separate [music terms](https://elevenlabs.io/music-terms). Higgsfield may also use what you send and get to improve its models.

VeeCut writes "AI-generated with Higgsfield", the model and your words into the project's sources.

## Waiting, resuming and recovery

Waiting stops after two minutes or Ctrl-C; the job keeps running at Higgsfield. Its ID stays in `veecut generate jobs`. Resume with `veecut generate wait JOB_ID`; it uses the original project unless you pass another `-p`, and never creates a second paid job. Repeat `--add` and `--at` when resuming if you want B-roll placement.

If VeeCut stops before saving a newly created job's ID, the next generation or `veecut generate jobs` checks Higgsfield's job list for the same model, prompt and creation time. A single match restores the job and its spend record without generating again. When Higgsfield failed and its list shows no such job after two minutes, nothing was made: the next try goes on as usual, and nothing is paid twice.

<details>
<summary>When VeeCut can't tell which job it was</summary>

Run `veecut generate jobs --reconcile` in a terminal. Choose a listed job ID or enter one you checked in Higgsfield; VeeCut verifies it directly even if the recent-job list is incomplete or unavailable. Press Enter to leave the pending record unchanged.

**Type `none` only after checking Higgsfield yourself and confirming no job was created.** Clearing the record allows another paid generation; a job that already exists may still have cost credits.

Recovery never needs manual edits to the jobs file or spend ledger, and `--yes` cannot answer the recovery prompt. The prompt shows the creation's fingerprint. If another window replaces or resolves that creation while you decide, your old answer is refused; run the recovery command again.

</details>
