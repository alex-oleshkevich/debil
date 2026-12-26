# Grandchildren may survive a hard kill

Agents end with the app even after `kill -9`, through `PR_SET_PDEATHSIG` on Linux. Programs an agent started itself, such as a dev server, can survive a hard kill. On macOS and Windows there is no equivalent in place. A cgroup, a job object or a small supervisor process would close this.
