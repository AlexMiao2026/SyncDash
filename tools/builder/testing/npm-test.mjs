import { resolve } from 'node:path';
import { runAlias } from '../../../Script/testing/test-alias.mjs';
import { suites } from './suites.mts';

const alias = process.env.npm_lifecycle_event;
if (!process.env.npm_execpath || !Object.hasOwn(suites, alias)) throw new Error('Use a package test script');
process.exitCode = await runAlias(resolve(import.meta.dirname, '../../..'), 'syncdash', alias, suites[alias],
  alias === 'check:cross' ? { partialExitCode: 2 } : undefined);
