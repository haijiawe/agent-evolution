// A scripted OpenAI-compatible provider for the SSH remote-shell acceptance run.
// First request: one `shell` tool call. After the tool result comes back: a
// final text that quotes the tool output, so the transcript proves the round
// trip. Not part of the product; this is evidence tooling under audit/.

import http from 'node:http';

const port = Number(process.argv[2] || 8899);
const requests = [];

const TOOL_CALL = 'call_ssh_acceptance';
const COMMAND =
  "printf 'remote-chat:%s\\n' \"$(pwd)\" && printf 'chat-ok\\n' > chat-output.txt";

const hasToolResult = (request) =>
  (request.messages ?? []).some((message) => message.role === 'tool');

const server = http.createServer((req, res) => {
  if (req.method !== 'POST' || !(req.url || '').endsWith('/chat/completions')) {
    res.writeHead(404, { 'content-type': 'text/plain' });
    res.end('not found');
    return;
  }
  let body = '';
  req.on('data', (chunk) => {
    body += chunk;
    if (body.length > 4 << 20) req.destroy();
  });
  req.on('end', () => {
    let parsed;
    try {
      parsed = JSON.parse(body);
    } catch {
      res.writeHead(400, { 'content-type': 'text/plain' });
      res.end('bad json');
      return;
    }
    requests.push(parsed);
    const toolMessage = (parsed.messages ?? []).find(
      (message) => message.role === 'tool',
    );
    if (toolMessage) {
      const content =
        typeof toolMessage.content === 'string'
          ? toolMessage.content
          : JSON.stringify(toolMessage.content);
      console.log(`TOOL_RESULT ${JSON.stringify(content)}`);
    }

    res.writeHead(200, {
      'content-type': 'text/event-stream',
      'cache-control': 'no-cache',
      connection: 'keep-alive',
    });
    const chunk = (delta, finishReason = null) =>
      `data: ${JSON.stringify({
        id: 'chatcmpl-ssh-acceptance',
        object: 'chat.completion.chunk',
        created: 1,
        model: 'ssh-acceptance',
        choices: [{ index: 0, delta, finish_reason: finishReason }],
      })}\n\n`;
    const text = (value) => {
      res.write(chunk({ role: 'assistant', content: '' }));
      res.write(chunk({ content: value }));
      res.write(chunk({}, 'stop'));
      res.write('data: [DONE]\n\n');
      res.end();
    };

    if (hasToolResult(parsed)) {
      const content =
        typeof toolMessage.content === 'string'
          ? toolMessage.content
          : JSON.stringify(toolMessage.content);
      text(`REMOTE CHAT OK\n${content}`);
    } else {
      res.write(
        chunk({
          role: 'assistant',
          content: null,
          tool_calls: [
            {
              index: 0,
              id: TOOL_CALL,
              type: 'function',
              function: {
                name: 'shell',
                arguments: JSON.stringify({
                  command: COMMAND,
                  description: 'ssh acceptance probe',
                }),
              },
            },
          ],
        }),
      );
      res.write(chunk({}, 'tool_calls'));
      res.write('data: [DONE]\n\n');
      res.end();
    }
  });
});

server.listen(port, '127.0.0.1', () => {
  console.log(`LISTENING http://127.0.0.1:${port}/v1`);
});

process.on('SIGINT', () => {
  console.log(`REQUESTS ${requests.length}`);
  server.close(() => process.exit(0));
});
