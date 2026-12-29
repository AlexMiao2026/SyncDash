// Run from the project root. Keep the complete matrix for replay against Git history.
import { writeFileSync } from 'node:fs';
import { compileParameters, compilePolicy } from './testing/catalog.mts';
import { parseMatrix, policyFile, replayExamples } from './testing/selection.mts';

const matrix = parseMatrix(compilePolicy());
replayExamples(matrix);
const parameters = compileParameters();
for (const [file, data] of [[policyFile, matrix], ['tools/builder/parameters.json', parameters]] as const) {
  writeFileSync(file, JSON.stringify(data, null, 2) + '\n');
}
