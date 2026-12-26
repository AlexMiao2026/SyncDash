// File sizes in MiB. Both the offline mockup and the isolated webview checks use these rows.
const workspaceSample = {
  jobs: [
    ['Studio library', 'sync', '/Studio', '/Volumes/Studio'],
    ['Project backups', 'mirror', '/Projects', '/Volumes/Backups', '/Volumes/Secondary'],
    ['Field recordings', 'enrich', '/Recordings', 'ssh://studio/srv/Audio'],
  ],
  sshTargetNote: 'target: ssh:// is not probed while editing. Compare checks the connection and directory.',
  differences: [
    ['Design/Artboard.fig', 'copy', 42], ['Design/Palette.ase', 'update', 1],
    ['Design/Type guide.pdf', 'copy', 4], ['Design/Archive.ai', 'move', 27, 'Design/Version 1.ai'],
    ['Design/Notes.md', 'conflict', 1], ['Exports/Intro.mp4', 'update', 38],
    ['Exports/Titles.mov', 'copy', 225], ['Exports/Still.png', 'delete', 3],
    ['Exports/Proof.jpg', 'copy', 2], ['Sound/Dialogue.wav', 'copy', 10],
    ['Sound/Scene 03.wav', 'update', 8], ['Sound/Take 01.wav', 'delete', 2],
  ],
  identical: [
    ['Design/Logo.svg', 1], ['Exports/Master.mp4', 210], ['Sound/Piano.wav', 23],
  ],
};
