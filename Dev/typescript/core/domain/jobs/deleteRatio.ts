const percent = new Intl.NumberFormat('en-US', { style: 'percent', maximumSignificantDigits: 17 });

export function deleteRatioEnabled(ratio: number): boolean {
  return ratio > 0 && ratio < 1;
}

export function deleteRatioLabel(ratio: number): string {
  return deleteRatioEnabled(ratio) ? `≥${percent.format(ratio)}` : 'off';
}

export const DELETE_RATIO_HELP = 'Check each side separately. When there are replacements, also count replacements and deletions together if they total at least two. Warnings require review before manual Apply and stop unattended AutoScan Apply. Review also highlights large updates and moves.';
