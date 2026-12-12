# The chat

- **CHAT-1** A message typed in the chat goes to the conversation the chat shows, however long it has gone
  unused, and its reply shows there; a chat showing *New conversation* starts a new one. A spoken command
  goes to the conversation last used, unless it has gone unused for an hour (`SAAMBHA_CONVERSATION_TTL`
  seconds): then it starts a new conversation, and the chat shows that one. A conversation is used when a
  command runs in it and when it's opened (picked in the chat, or opened by `saambha`).
- **CHAT-2** The chat keeps showing its conversation, however long it goes unused and however often the
  chat is hidden and shown again, until another is picked, *New conversation* is clicked, or a spoken
  command starts one.
