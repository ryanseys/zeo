# `require "psych"` alone does not define `YAML`; this file is what does.
require "psych"

YAML = Psych
YAML::LOADER_VERSION = "0.4.0"
