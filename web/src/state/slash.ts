// Slash commands typed into the composer.
//
// They are commands *of the surface*, not messages: a recognised command never
// reaches the server, because none of them is something the model should read as
// an instruction. Keeping the parsing here (and not in an effect) is what makes
// the rule testable without a DOM: the composer only applies the answer.
//
// A line that begins with `/` but is not a command is refused rather than sent:
// a typo that silently becomes a message the model must interpret is worse than
// a sentence saying which commands exist. A message that really has to start
// with a slash can be written with a leading space (see LITERAL_PREFIX_HINT).

export interface SlashOutcome {
  /** True when the text was a command and must not be sent as a message. */
  handled: boolean;
  /** The plan flag after the command, when the command changes it. */
  plan?: boolean;
  /** One sentence for the user, shown in the composer strip. */
  message?: string;
}

export const SLASH_HELP = '可用命令：/plan 切换计划模式（这一回合只看不改）；/help 列出它们。';

const LITERAL_PREFIX_HINT = '要以 / 开头的消息原样发出，前面加一个空格。';

export function runSlash(text: string, plan: boolean): SlashOutcome {
  // Leading whitespace is the escape hatch, so the test is on the raw text.
  if (!text.startsWith('/')) return { handled: false };
  const word = text.trim().toLowerCase();
  if (word === '/plan') {
    const next = !plan;
    return {
      handled: true,
      plan: next,
      message: next ? '计划模式：开。这一回合只有读取、搜索与抓取。' : '计划模式：关。',
    };
  }
  if (word === '/help') return { handled: true, message: SLASH_HELP };
  return {
    handled: true,
    message: `没有这个命令：${text.trim()}。${SLASH_HELP}${LITERAL_PREFIX_HINT}`,
  };
}
