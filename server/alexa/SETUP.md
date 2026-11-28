# Your own Alexa skill for klang

klang-server contains a small Alexa custom skill that plays your Navidrome
library on an Echo with Alexa's Audio Player. Amazon does not let one skill
serve everybody's private server, so you create your own private copy. It
takes about fifteen minutes and costs nothing.

The skill speaks **German by default** (`de-DE`, invocation name "klang",
`interaction-model.de-DE.json`). An English model is included as well
(`interaction-model.en-US.json`); klang-server answers in English for every
`en-*` locale. Other languages: copy a model, translate the sample phrases,
and add a text table in `klang-server/klang/alexa.py` (`TEXT`).

## What you need

- klang running with a public `DOMAIN` and working HTTPS (Amazon only calls
  HTTPS endpoints with a certificate from a trusted CA; Caddy's automatic
  certificate is fine).
- An Amazon account: the one your Echos are registered to, or one you invite
  later (see the beta test below).

## 1. Settings in `.env`

```dotenv
COMPOSE_PROFILES=alexa            # add to what you already have, comma separated
PUBLIC_BASE=https://music.example.com
ALEXA_PATH_TOKEN=<openssl rand -hex 24>
ALEXA_SKILL_ID=                   # filled in at step 6
NAVIDROME_USER=admin              # the Navidrome user the skill plays as
NAVIDROME_PASSWORD=<its password>
```

`ALEXA_PATH_TOKEN` is part of the endpoint URL and keeps strangers from even
reaching the skill code; Amazon's request signature is checked as well.

## 2. Create the skill

1. Open <https://developer.amazon.com/alexa/console/ask> and sign in.
2. **Create Skill**:
   - Name: `klang` (anything you like).
   - Primary locale: **German (DE)** (or English (US) with the English model).
   - Type of experience: **Music & Audio**; model: **Custom**.
   - Hosting: **Provision your own**.
   - Template: **Start from Scratch**.

## 3. Interaction model

**Build → Interaction Model → JSON Editor**: replace everything with the
content of `interaction-model.de-DE.json` (or `.en-US.json`), then **Save**
and **Build skill**.

The invocation name is `klang`. If the console insists on two words, use
something like `klang musik` and say that instead of "klang" below (and in
the Home Assistant package).

## 4. Audio Player interface

**Build → Interfaces**: switch **Audio Player** on, **Save Interfaces**, then
build the model again. Without it the Echo answers "Dieses Gerät kann über
klang nichts abspielen".

## 5. Endpoint

**Build → Endpoint**: **HTTPS**, Default Region:

```
https://music.example.com/k/<ALEXA_PATH_TOKEN>/alexa
```

SSL certificate type: **My development endpoint has a certificate from a
trusted certificate authority**. **Save Endpoints**.

## 6. Skill ID into `.env`

Copy the skill ID (`amzn1.ask.skill....`, shown at the top of the Endpoint
page or in the skill list) into `.env` as `ALEXA_SKILL_ID`, then

```bash
docker compose up -d
docker compose logs klang-server | grep "alexa on"
```

klang-server only answers requests carrying this skill ID.

## 7. Test (development stage)

**Test** tab: set **Skill testing is enabled in** to **Development**. Every
Echo on the same Amazon account now has the skill:

- "Alexa, öffne klang" (plays a queue sent from the app, else asks)
- "Alexa, sag klang spiele Musik von …", "… das Album …", "… das Lied … von …",
  "… die Playlist …", "… zufällige Musik"
- then "Alexa, Pause / weiter / nächstes Lied / vorheriges Lied / stopp",
  and the Echo's own buttons.

English: "Alexa, open klang", "Alexa, ask klang to play music by …", and so on.

A skill in development never has to be published or certified.

## 8. Family and friends: beta test

Echos on other Amazon accounts get the skill through a beta test (up to 500
testers, 90 days at a time, renewable):

1. **Distribution** tab: fill in the required store fields (short and long
   description, an example phrase, two icons, category, privacy questions;
   nothing is published by this). Save.
2. **Availability** → **Beta Test**: add the testers' Amazon e-mail
   addresses and start the beta test.
3. Each tester accepts the invitation e-mail and enables the skill in the
   Alexa app.

They play your library as `NAVIDROME_USER`. Never submit the skill for
certification: it is meant to stay private.

## 9. "Send to Echo" from the app (optional)

The app can hand its queue to an Echo. That needs Home Assistant with the
**Alexa Media Player** integration (installed through HACS), which can make an
Echo hear a text command:

1. Install Alexa Media Player via HACS and sign in with the Amazon account of
   your Echos. Note the entity ids of the Echos (`media_player.kitchen_echo`).
2. Copy `home-assistant/klang.yaml` into Home Assistant's `packages/` folder,
   set `fallback_echo` in it, and add `klang_webhook_id` to `secrets.yaml`.
   Restart Home Assistant.
3. In klang's `.env`:

   ```dotenv
   HA_WEBHOOK_URL=http://192.168.1.10:8123   # how klang-server reaches Home Assistant
   HA_WEBHOOK_ID=<the same id as klang_webhook_id>
   ECHOS=kitchen_echo=Kitchen,living_room_echo=Living room
   ```

4. `docker compose up -d`. The speakers appear in the app.

What happens: the app posts the song ids to `/klang-echo/play`; klang-server
keeps them as the pending queue for five minutes and calls the webhook; Home
Assistant makes that Echo hear "öffne klang"; the skill starts, finds the
pending queue and plays it from where the app was.

## Testing without an Echo

Set `QUEUE_TOKEN` in `.env`. A request with the header `X-Klang-Token:
<QUEUE_TOKEN>` skips the signature and timestamp check (the skill ID still
has to match):

```bash
curl -s https://music.example.com/k/$ALEXA_PATH_TOKEN/alexa \
  -H "X-Klang-Token: $QUEUE_TOKEN" -H 'Content-Type: application/json' \
  -d '{"version":"1.0","context":{"System":{"device":{"deviceId":"test","supportedInterfaces":{"AudioPlayer":{}}},"application":{"applicationId":"'$ALEXA_SKILL_ID'"}}},"request":{"type":"IntentRequest","locale":"de-DE","intent":{"name":"ShuffleLibraryIntent"}}}'
```

The answer holds an `AudioPlayer.Play` directive with a signed stream URL you
can open in a browser.

## Troubleshooting

| Symptom | Look at |
| --- | --- |
| "Problem with the requested skill's response" | `docker compose logs klang-server`; "rejected" lines name the reason (signature, skill ID, stale request) |
| Endpoint 502 | the `alexa` profile is not running (`docker compose ps alexa`) |
| Endpoint 404 | `ALEXA_*`, `PUBLIC_BASE` (https) or the Navidrome login missing; the log says which |
| Skill talks but plays nothing | Audio Player interface off, or `PUBLIC_BASE` not reachable from the internet |
| Echo silent after "send to Echo" | Home Assistant's log, the Alexa Media Player login, the phrase in `klang.yaml` |
