- **`gruntas doctor` warns when the server stops at logout.** On Linux with
  linger off, doctor passed the server; it now shows `!` with the one
  command that fixes it. It is a check of its own, `linger`, in the JSON.
