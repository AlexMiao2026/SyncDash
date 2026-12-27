import type { SshDiagnostic } from '#core/types/generated/SshDiagnostic.ts';
import type { SshIssue } from '#core/types/generated/SshIssue.ts';

export const SSH_GUIDANCE: Record<SshIssue, readonly [string, string]> = {
  timeout: ['Connection timed out', 'Check whether the device is awake and the network route is available.'],
  channel_closed: ['Connection closed', 'Check the network route and SSH service if this repeats.'],
  unreachable: ['Host unreachable', 'Check the network route. If you use Tailscale, confirm both devices are connected.'],
  refused: ['Connection refused', 'Verify the SSH port and confirm the SSH service is running.'],
  name_resolution: ['Host name unavailable', 'Check the saved host name and the OpenSSH alias on this device.'],
  configuration: ['SSH configuration unavailable', 'Check the SSH profile and identity file on this device.'],
  folder_missing: ['Folder missing', 'Verify the saved folder path on the remote device.'],
  not_directory: ['Expected a folder', 'Select a directory on the remote device.'],
  host_key: ['Host identity unverified', 'Verify the host fingerprint with the server owner before updating trusted hosts.'],
  authentication: ['Sign-in failed', 'Check the account, SSH agent and key access on this device.'],
  permission: ['Access denied', 'Check the account’s permissions on the remote folder.'],
  subsystem: ['SFTP unavailable', 'Check that the SSH server provides SFTP for this account.'],
  endpoint_changed: ['Endpoint changed', 'Confirm the saved host and folder, then run Compare again.'],
  lease_changed: ['Folder lock changed', 'Check for another sync in either folder. Run a fresh Compare when it finishes.'],
  protocol: ['Unexpected SFTP response', 'Check the remote SFTP service and its supported operations.'],
  stopped: ['Reconnect stopped', 'When ready, run Compare again and review the remaining changes.'],
  unknown: ['SSH connection failed', 'Verify the SSH host, account and folder. Check the run log for more details.'],
};

export function readDiagnostic(value: unknown, retrying: boolean): SshDiagnostic | null {
  if (value == null) return null;
  if (typeof value !== 'object') throw new Error('invalid SSH diagnostic');
  const { state, issue, elapsed_ms } = value as SshDiagnostic;
  if (!['retrying', 'restored', 'blocked', 'stopped'].includes(state)
    || (state === 'retrying') !== retrying
    || typeof issue !== 'string' || !Object.hasOwn(SSH_GUIDANCE, issue)
    || !Number.isSafeInteger(elapsed_ms) || elapsed_ms < 0) {
    throw new Error('invalid SSH diagnostic');
  }
  return { state, issue, elapsed_ms };
}
