export interface ImeState {
  draft: string;
  composing: boolean;
}

export type ImeAction =
  | { type: "compositionStart" }
  | { type: "change"; value: string; isComposing?: boolean }
  | { type: "compositionEnd"; value: string }
  | { type: "externalSync"; value: string };

export interface ImeTransitionResult {
  state: ImeState;
  commit?: string;
}

/**
 * 画布节点文本输入 IME 状态机：
 * 组合拼音期间只更新本地草稿，不向 ReactFlow 节点状态提交也不接受外部覆盖，
 * 选词上屏（compositionEnd）时一次性提交，彻底避免 WebView2 中断中文输入法组合或乱序吞字。
 */
export function imeTransition(state: ImeState, action: ImeAction): ImeTransitionResult {
  switch (action.type) {
    case "compositionStart":
      return { state: { ...state, composing: true } };
    case "change": {
      const composing = state.composing || Boolean(action.isComposing);
      return {
        state: { draft: action.value, composing },
        commit: composing ? undefined : action.value,
      };
    }
    case "compositionEnd":
      return {
        state: { draft: action.value, composing: false },
        commit: action.value,
      };
    case "externalSync":
      if (state.composing) {
        return { state };
      }
      return { state: { draft: action.value, composing: false } };
  }
}

interface EditableTargetLike {
  tagName?: string;
  isContentEditable?: boolean;
}

export function isEditableCanvasTarget(target: unknown): boolean {
  if (!target || typeof target !== "object") return false;
  const el = target as EditableTargetLike;
  const tag = typeof el.tagName === "string" ? el.tagName.toUpperCase() : "";
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || Boolean(el.isContentEditable);
}

interface KeyEventLike {
  target?: unknown;
  key?: string;
  keyCode?: number;
  isComposing?: boolean;
  shiftKey?: boolean;
}

/**
 * 只要键盘事件源自画布内的输入控件或处于 IME 组合态（含 keyCode === 229 / Process），
 * 就阻断向 ReactFlow NodeWrapper 及 document 级 useKeyPress（Shift/Space/Backspace 等）冒泡。
 */
export function shouldIsolateCanvasKeyEvent(event: KeyEventLike): boolean {
  if (event.isComposing || event.key === "Process" || event.keyCode === 229) {
    return true;
  }
  return isEditableCanvasTarget(event.target);
}
