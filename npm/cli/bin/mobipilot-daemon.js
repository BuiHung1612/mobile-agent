#!/usr/bin/env node
'use strict';
// mobipilot-daemon, through the launcher (../shim.js), which runs the binary of this host's platform package.
require('../shim.js').run('mobipilot-daemon');
