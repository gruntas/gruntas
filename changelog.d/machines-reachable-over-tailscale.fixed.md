- **`gruntas machines` finds every machine of yours that is on Tailscale.**
  It knew a machine's Tailscale address only from that machine's newest
  session, which often had none, so machines that were up showed "no
  tailnet address known". Each machine now names its address, sealed for
  your own machines alone, as its server announces it.
