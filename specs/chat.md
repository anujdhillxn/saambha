# The chat

- **CHAT-1** A message typed in the chat goes to the conversation the chat shows, however long it has gone
  unused, and its reply shows there; a chat showing *New conversation* starts a new one. A spoken command
  goes to the conversation last used, unless it has gone unused for an hour (`SAAMBHA_CONVERSATION_TTL`
  seconds): then it starts a new conversation, and the chat shows that one. A conversation is used when a
  command runs in it and when it's opened (picked in the chat, or opened by `saambha`).
- **CHAT-2** The chat keeps showing its conversation, however long it goes unused and however often the
  chat is hidden and shown again, until another is picked, *New conversation* is clicked, or a spoken
  command starts one.
- **CHAT-3** Once a conversation has run in any harness (`claude`, `agy`, or `builtin`), the chat shows its
  context bar with the tokens the conversation's last model request used out of the model's context window,
  kept across restarts. For `agy`, Gemini models use a 1M token window and other models use 200K (1M once
  usage exceeds 200K).
- **CHAT-4** Clicking the context bar (or crossing the auto-compact threshold before a command) compacts the
  conversation in `agy` by sending `/compact` to its session, and the context bar reflects the compacted
  size.
- **CHAT-5** While a command runs in the shown conversation, the chat shows live activity below the messages:
  each tool step taken (checked once done, spinning while running), and when no tool step is running (before
  the first tool call, during compaction, or after every step finishes), a spinner row labelled with the
  current task (such as `Thinking` or `Compacting`, or `Thinking` once prior steps have finished). The live
  activity clears once the reply arrives or the run stops, and only appears in the conversation that is
  running.
- **CHAT-6** The chat's header bar (sidebar toggle, conversation title, status indicator, menu, pop-out and
  close buttons) spans the full width of the card and window above both the sidebar and the conversation.
  The sidebar sits below the header bar on the left, separated from the header by a hairline border and from
  the conversation by a vertical hairline border.
- **CHAT-10** Below the header bar, a narrow rail of three icon buttons (*Conversations*, *Tasks* and
  *Agents*, top to bottom) sits on the far left of the card and window, left of the sidebar, whether or
  not the sidebar is open. The sidebar shows one section at a time: *Conversations* the
  conversation list and *New conversation*, *Tasks* the scheduled tasks, *Agents* an empty section. The
  rail's button for the section shown is marked as active while the sidebar is open. Clicking a button
  opens the sidebar on its section; clicking the active one closes the sidebar, as does the header's
  sidebar toggle, which opens it again on the section last shown. The *Tasks* button carries a dot while a
  task has something unread. The chat opens on *Conversations*.
