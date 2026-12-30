## Connect a client

Launch Mallet with a disposable copy of a map. Open **Edit → Mallet Options → Automation** and check the local address. If you change the server port or enable the server, restart Mallet. For a client that accepts an HTTP MCP configuration, use the address shown there.

```json
{
  "mcpServers": {
    "mallet": {
      "type": "http",
      "url": "http://127.0.0.1:7414/mcp"
    }
  }
}
```

Keep this service local and connect only tools you trust. To work with other people over the internet, use [Multiplayer](../multiplayer/). The multiplayer endpoint serves a different protocol.

## Inspect before editing

1. Ask the client to call **get_status** and **list_tabs**. Compare the active editor tab with the agent tab before making changes.
2. Select an object in Mallet and ask the client to call **get_user_view**. To work on that selection, use **select** with **user_selection** on the same tab.
3. Ask for a **screenshot** from the user view and compare it with the agent’s own view. Try a small edit on the disposable map and undo it.
4. For a set of related changes, **batch** combines the edits into one undo step. Choose **undo** for its error handling if the whole change should roll back on failure.

The [MCP tool reference](../mcp/) lists the individual calls. On a shared map, the independent camera can appear as a [separate multiplayer guest](../multiplayer/#verify).
