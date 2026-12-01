// The unlock methods of a keyring, as the cards and the settings name them.

import type { JSX } from "solid-js";
import type { Method } from "../../bindings/Method";
import { ChipIcon, CodeSheetIcon, KeyIcon, TokenIcon } from "../../components/icons";

export const METHOD_LABELS: Record<Method, { label: string; note: string; icon: () => JSX.Element }> = {
  password: { label: "Password", note: "Type the keyring's password", icon: () => <KeyIcon /> },
  recovery_code: { label: "Recovery code", note: "The code you saved when it was made", icon: () => <CodeSheetIcon /> },
  security_key: { label: "Security key", note: "Your FIDO2 key, with a touch", icon: () => <TokenIcon /> },
  tpm: { label: "This computer's TPM", note: "Unlocks only on this computer, with a PIN", icon: () => <ChipIcon /> },
};

export const CREATE_NOTES: Record<Method, string> = {
  password: "A password only you know. Stronger when long.",
  recovery_code: "",
  security_key: "Needs the key and a touch. A recovery code is made too.",
  tpm: "Bound to this computer and a PIN. A recovery code is made too.",
};
