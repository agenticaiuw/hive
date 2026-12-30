export type ComposerTarget =
  | { kind: 'home' }
  | { kind: 'project'; slug: string; folder?: string }
  | { kind: 'task'; taskId: number; title?: string; project?: string }
  | { kind: 'decision'; taskId: number; question: string; project?: string }
  | { kind: 'subagent'; subagentId: string; name: string; project?: string };

export type InlineQuoteKind = 'image' | 'task' | 'decision' | 'text' | 'file-line' | 'element' | 'local-file';

export interface InlineQuotePayload {
  id: string; kind: InlineQuoteKind; label: string;
  text?: string; src?: string; taskId?: number; path?: string; line?: number; selector?: string;
  fileSize?: number; localPathRef?: boolean;
}
export interface ComposerRuntimeAccount {
  id: string; label: string; installed?: boolean; signed_in?: boolean;
  default?: boolean; default_model?: string; default_effort?: string; detail?: string;
}
export interface ComposerRuntimeCatalog {
  accounts: ComposerRuntimeAccount[];
  models: Record<string, string[]>;
  efforts: Record<string, Record<string, string[]>>;
}
export interface ComposerRuntimeSelection {
  provider: string; model: string; effort: string;
}
export interface ComposerSubmitPayload {
  target: ComposerTarget; text: string; inlineQuotes: InlineQuotePayload[]; attachments: File[]; composedText?: string; provider?: string; model?: string; effort?: string;
}
export interface ComposerDraft { html: string; quotes: InlineQuotePayload[]; }
