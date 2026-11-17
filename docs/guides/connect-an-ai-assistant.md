# Connect an AI assistant to your notes

A FnSpeak server speaks MCP, so an AI assistant can search and read the notes and meetings you have synced. The assistant sees exactly what your account can see: your own items and anything shared with your teams.

This needs a server ([your own](run-your-own-server.md) or FnSpeak Cloud) and **Sync notes and meetings** turned on in FnSpeak's **Account** settings.

To let an assistant read the notes on one Mac with no server at all, use the local MCP helper described in the main [README](../../README.md).

## 1. Create a token for the assistant

Each assistant gets its own token, so you can cut one off without affecting the others. Use a token you already have to make it; the page your sign-in link opens shows one:

```bash
curl -X POST https://your-server/v1/tokens \
    -H "Authorization: Bearer fst_…" \
    -H "Content-Type: application/json" \
    -d '{"name": "Claude"}'
```

The answer contains the new token and its id. Save both: the token goes into the assistant, and the id is what you delete later.

## 2. Add the server to the assistant

In Claude Code:

```bash
claude mcp add --transport http fnspeak https://your-server/mcp \
    --header "Authorization: Bearer fst_…"
```

In a client that uses a JSON configuration file:

```json
{
  "mcpServers": {
    "fnspeak": {
      "type": "http",
      "url": "https://your-server/mcp",
      "headers": { "Authorization": "Bearer fst_…" }
    }
  }
}
```

## What the assistant can do

| Tool | What it does |
|---|---|
| `search_notes` | Full-text search across notes |
| `get_note` | Read one note |
| `list_meetings` | List meetings, optionally since a date |
| `get_meeting` | Read a meeting, with or without its transcript |
| `get_meeting_summary` | Read a meeting's summary |
| `list_action_items` | List action items from meetings |
| `create_note` | Save a new note |

Notes and meetings are also available as Markdown resources at `fnspeak://notes/{id}` and `fnspeak://meetings/{id}`.

## Removing access

Delete the assistant's token:

```bash
curl -X DELETE https://your-server/v1/tokens/{id} -H "Authorization: Bearer fst_…"
```

`GET /v1/tokens` lists your tokens and their ids.
