import { createRoot } from "react-dom/client";
import type { ReactElement } from "react";
import type {
  IDKitInviteCodeRequestWidgetProps,
  IDKitRequestWidgetProps,
  IDKitSessionWidgetProps,
} from "./types/widget";
import { IDKitInviteCodeRequestWidget } from "./widget/IDKitInviteCodeRequestWidget";
import { IDKitRequestWidget } from "./widget/IDKitRequestWidget";
import { IDKitSessionWidget } from "./widget/IDKitSessionWidget";

export {
  all,
  any,
  CredentialRequest,
  enumerate,
  IDKitErrorCodes,
} from "@worldcoin/idkit-core";
export type {
  CredentialType,
  IDKitDebugReport,
  IDKitResult,
  RpContext,
} from "@worldcoin/idkit-core";

// Keep the preset/constraints union intact when removing the lifecycle props.
type StandaloneOptions<Props> = Props extends unknown
  ? Omit<Props, "open" | "onOpenChange"> & { onClose?: () => void }
  : never;

export type StandaloneRequestOptions =
  StandaloneOptions<IDKitRequestWidgetProps>;
export type StandaloneInviteCodeRequestOptions =
  StandaloneOptions<IDKitInviteCodeRequestWidgetProps>;
export type StandaloneSessionOptions =
  StandaloneOptions<IDKitSessionWidgetProps>;

export interface StandaloneWidgetHandle<Options> {
  /** Dismiss the widget and cancel its active bridge poll. */
  close(): void;
  /** Replace the options for the open widget, including config used on retry. */
  update(options: Options): void;
}

function mount<Options extends { onClose?: () => void }>(
  current: Options,
  widget: (
    options: Options,
    onOpenChange: (open: boolean) => void,
  ) => ReactElement,
): StandaloneWidgetHandle<Options> {
  // ShadowHost attaches the visible dialog to document.body.
  const root = createRoot(document.createElement("div"));
  let closed = false;

  function close() {
    if (closed) return;
    closed = true;
    // onOpenChange can run during the widget's effects.
    queueMicrotask(() => {
      root.unmount();
      current.onClose?.();
    });
  }
  const onOpenChange = (open: boolean) => {
    if (!open) close();
  };

  function update(options: Options) {
    if (closed) return;
    current = options;
    root.render(widget(options, onOpenChange));
  }

  update(current);
  return { close, update };
}

/** Open the proof request widget from browser code without a React host. */
export function openRequest(options: StandaloneRequestOptions) {
  return mount(options, ({ onClose, ...props }, onOpenChange) => (
    <IDKitRequestWidget {...props} open onOpenChange={onOpenChange} />
  ));
}

/** Open the invite-code widget from browser code without a React host. */
export function openInviteCodeRequest(
  options: StandaloneInviteCodeRequestOptions,
) {
  return mount(options, ({ onClose, ...props }, onOpenChange) => (
    <IDKitInviteCodeRequestWidget {...props} open onOpenChange={onOpenChange} />
  ));
}

/** Open the session proof widget from browser code without a React host. */
export function openSession(options: StandaloneSessionOptions) {
  return mount(options, ({ onClose, ...props }, onOpenChange) => (
    <IDKitSessionWidget {...props} open onOpenChange={onOpenChange} />
  ));
}
