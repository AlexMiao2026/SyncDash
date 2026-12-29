import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';
import type { RecoveryItem } from '#core/types/generated/RecoveryItem.ts';

export interface RecoveryAction {
  label: string;
  open: () => void;
}

export interface LogPanelProps {
  target: InspectionTarget | null;
  sharedTarget: InspectionTarget | null;
  storageTarget: { owner: InspectionTarget; label: string; shared: boolean; autoApply: boolean } | null;
  recoveryAction: (item: RecoveryItem) => RecoveryAction | null;
  jobId: string | null;
  reloadKey: number;
  busy: boolean;
  onPaired: (name: string) => Promise<void>;
  onClose: () => void;
  onSettings: () => void;
  onError: (message: string) => void;
}
