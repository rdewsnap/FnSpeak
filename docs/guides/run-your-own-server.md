# Run your own FnSpeak server

FnSpeak works with no account and no server. A server adds four things: sync between your Macs, teams with a shared glossary and shared snippets, hosted cleanup and meeting summaries, and access for AI assistants over MCP. This guide sets one up with Docker.

Audio reaches the server only if you set up hosted dictation (`FNSPEAK_STT_API_KEY`) and someone picks it; the server passes it to the speech service and never logs or stores it. Otherwise speech is transcribed on each Mac, and the server only sees text people choose to sync or send for cleanup. Each dictation or cleanup request also carries up to 40 of that person's vocabulary words, to help spell them.

## What you need

- A machine with Docker and Docker Compose that your team can reach.
- A domain name pointing at it, for example `fnspeak.example.com`.
- Optional: an SMTP account, so sign-in links arrive by email.
- Optional: an API key from Anthropic or any OpenAI-compatible provider, for hosted cleanup and summaries.

## 1. Start the server

```bash
git clone https://github.com/rdewsnap/FnSpeak && cd FnSpeak
cp deploy/.env.example deploy/.env
```

Open `deploy/.env` and set the three required values:

| Variable | Value |
|---|---|
| `POSTGRES_PASSWORD` | Any long random password |
| `FNSPEAK_SECRET` | The output of `openssl rand -hex 32` |
| `FNSPEAK_BASE_URL` | The address people will use, for example `https://fnspeak.example.com` |

Then start it:

```bash
docker compose -f deploy/docker-compose.yml up -d
curl http://localhost:8080/healthz
```

This runs two containers: the server on port 8080 and Postgres with its data in a Docker volume. The first start builds the server from source and takes a few minutes.

Keep `FNSPEAK_SECRET` safe and unchanged. Changing it signs everyone out.

## 2. Put HTTPS in front of it

The server speaks plain HTTP on port 8080. Put a reverse proxy in front that handles HTTPS. With Caddy, the whole configuration is:

```
fnspeak.example.com {
    reverse_proxy localhost:8080
}
```

Then add this to `deploy/.env` so rate limits see each person's real address instead of the proxy's:

```
FNSPEAK_TRUST_PROXY=1
```

Only set it behind a proxy that overwrites the `X-Forwarded-For` header, as Caddy and nginx do.

## 3. Turn on email

Without SMTP the server prints sign-in links in its log, which is fine for trying it out:

```bash
docker compose -f deploy/docker-compose.yml logs -f server
```

Those log lines include each person's email address, and deleting an account doesn't remove them, so clear old logs yourself if that matters.

For a team, fill in the SMTP values in `deploy/.env`:

```
FNSPEAK_SMTP_HOST=smtp.example.com
FNSPEAK_SMTP_PORT=587
FNSPEAK_SMTP_USERNAME=…
FNSPEAK_SMTP_PASSWORD=…
FNSPEAK_SMTP_FROM=fnspeak@example.com
```

Team invites are sent by email too, so teams need this.

To offer "Continue with Google" as well, create an OAuth client of type "web application" in Google Cloud, allow the redirect URI `<FNSPEAK_BASE_URL>/v1/auth/google/callback`, and set `FNSPEAK_GOOGLE_CLIENT_ID` and `FNSPEAK_GOOGLE_CLIENT_SECRET`.

## 4. Turn on hosted cleanup (optional)

With an API key set, people can choose your server as their cleanup provider instead of running a model on their Mac, and meetings get summaries.

```
FNSPEAK_LLM_PROVIDER=anthropic
FNSPEAK_LLM_API_KEY=…
FNSPEAK_LLM_MODEL=claude-haiku-5-5
```

For any OpenAI-compatible provider, set `FNSPEAK_LLM_PROVIDER=openai` and `FNSPEAK_LLM_BASE_URL` to its address. Leave the key empty to keep hosted cleanup off.

The server forwards dictation text to that provider and does not log or store it. You pay the provider for what your team uses.

## 5. Apply changes

After editing `deploy/.env`:

```bash
docker compose -f deploy/docker-compose.yml up -d
```

## Who can sign in

Anyone who can reach the server and receive a sign-in link can create an account. A new account sees only its own notes; it joins a team only by invitation. If the server should be private to your company, keep it on your internal network or behind a VPN.

## Updating

```bash
git pull
docker compose -f deploy/docker-compose.yml up -d --build
```

Database changes are applied automatically when the server starts.

## Backups

Everything is in Postgres. Dump it on a schedule and keep the file somewhere else:

```bash
docker compose -f deploy/docker-compose.yml exec postgres \
    pg_dump -U fnspeak fnspeak > fnspeak-backup.sql
```

Back up `deploy/.env` as well. Without the same `FNSPEAK_SECRET`, restored sign-in tokens stop working.

## A single small machine on Fly.io

`deploy/fly.toml` is an example for one Fly.io machine with SQLite on a volume, which is enough for a small team. From the repository root:

```bash
fly launch --no-deploy --copy-config --config deploy/fly.toml
fly volumes create fnspeak_data --size 1 --config deploy/fly.toml
fly secrets set FNSPEAK_SECRET=$(openssl rand -hex 32) --config deploy/fly.toml
fly deploy --config deploy/fly.toml --dockerfile deploy/Dockerfile .
```

Change `app` and `FNSPEAK_BASE_URL` in the file to your own names first, and set SMTP and API keys with `fly secrets set`. For more than one machine, use Postgres: set `FNSPEAK_DATABASE_URL` as a secret and remove the `[mounts]` section.

## Next

- [Set up a team](set-up-a-team.md)
- [Connect an AI assistant](connect-an-ai-assistant.md)
- Every setting: [`crates/fnspeak-server/README.md`](../../crates/fnspeak-server/README.md)
