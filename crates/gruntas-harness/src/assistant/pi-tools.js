// gruntas's assistant tools, for the assistant's runs on pi (assistant/pi.rs). gruntas writes
// this file for each run, the tool list in place of the marker below, and starts pi with it and
// nothing else of anyone's: each call of a tool goes to the gruntas daemon that started pi, as an
// `editor` request of RPC mode's extension UI (its title the tool, its text the arguments), and
// the daemon's answer is the call's result. Nothing here acts: the daemon answers every call,
// once it has checked the tools pi declared to the model.

const TOOLS = /* gruntas: tools */ []
const ASK = 'gruntas-assistant:'

export default function assistant(pi) {
  // Only these run: any other tool pi would call is blocked before it does.
  const names = new Set(TOOLS.map(t => t.name))
  pi.on('tool_call', e => (names.has(e.toolName) ? undefined : { block: true, reason: `the assistant has no tool ${JSON.stringify(e.toolName)}` }))
  for (const tool of TOOLS) {
    pi.registerTool({
      name: tool.name,
      label: tool.name,
      description: tool.description,
      parameters: { type: 'object' },
      async execute(_id, params, _signal, _onUpdate, ctx) {
        const said = await ctx.ui.editor(ASK + tool.name, JSON.stringify(params ?? {}))
        let answer
        try {
          answer = JSON.parse(said ?? '')
        } catch {}
        if (typeof answer?.text !== 'string') throw new Error('gruntas did not answer the call')
        if (answer.isError) throw new Error(answer.text)
        return { content: [{ type: 'text', text: answer.text }], details: {} }
      },
    })
  }
}
