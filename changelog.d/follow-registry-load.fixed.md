- **Following a task on another machine asks the registry far less.** A
  delegated task's machine was looked up twice every two seconds and its
  log read again from the start each time; its presence is now read at
  most every five seconds, and its log from where the last look stopped.
