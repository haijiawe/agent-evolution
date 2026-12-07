import { t as tx } from '../../i18n';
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

export type SlashCommand = 'plan' | 'help';

export interface SlashOutcome {
  /** True when the text was a command and must not be sent as a message. */
  handled: boolean;
  /** The recognized command, when the surface should record it. */
  command?: SlashCommand;
  /** The plan flag after the command, when the command changes it. */
  plan?: boolean;
  /** One sentence for the user, shown in the composer strip. */
  message?: string;
}

export function slashHelp(): string {
  return tx('dyn.74b3916a79');
}

function literalPrefixHint(): string {
  return tx('dyn.f909da644b');
}

export function runSlash(text: string, plan: boolean): SlashOutcome {
  // Leading whitespace is the escape hatch, so the test is on the raw text.
  if (!text.startsWith('/')) return { handled: false };
  const word = text.trim().toLowerCase();
  const help = slashHelp();
  if (word === '/plan') {
    const next = !plan;
    return {
      handled: true,
      command: 'plan',
      plan: next,
      message: next ? tx("dyn.18d8b1a3f7") : tx("dyn.a79998f4e9"),
    };
  }
  if (word === '/help') return { handled: true, command: 'help', message: help };
  return {
    handled: true,
    message: tx("dyn.7623b6702b", { v1: text.trim(), v2: help, v3: literalPrefixHint() }),
  };
}
