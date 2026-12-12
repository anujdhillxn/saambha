# The chat

- **CHAT-3** Opening a conversation from the sidebar never stalls the panel: its spinners keep turning, and
  it answers clicks and keys, never pausing more than 50 ms, however long the conversation and the history
  are. This is judged with GTK drawing by cairo (`GSK_RENDERER=cairo`).
