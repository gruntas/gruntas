- **A task sent to another machine runs on an account that machine has and
  can use now.** It used to ask for this machine's default account, and
  was refused when the other machine had a different one. It now takes a
  ready account there for the same model, the one with the most usage left,
  and never one at its limit while another is ready. The line of where it
  runs names the account: `→ studio · claude`. When every account on the
  machine you named is at its limit, nothing is sent and you are told until
  when. `--model <account>/<model>` still means exactly that account.
