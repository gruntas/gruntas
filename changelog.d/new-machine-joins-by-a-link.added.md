- **A new machine joins your others by a link.** `gruntas setup` on a
  machine that isn't signed in prints one link, opens it in your browser
  (or draws a QR over ssh), and asks nothing: approve it where you use
  gruntas, and one of your machines adds this one. It then says the
  account it joined and the name it joined as, and whether it is ready for
  work. With none of your machines online it names them and its server
  keeps waiting; after 10 minutes with no approval it says how to start
  again. `gruntas setup --code` keeps the code flow.
