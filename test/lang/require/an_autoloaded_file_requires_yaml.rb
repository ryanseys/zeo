# `yaml.rb` runs with the file that requires it, and `YAML` exists from there.
$LOAD_PATH.unshift(File.join(__dir__, "an_autoloaded_file_requires_yaml"))
autoload :Settings, "settings"
p defined?(YAML)
p Settings.read("a: [1, two]"), Settings.versions, defined?(YAML)
__END__
nil
{"a" => [1, "two"]}
[String, String]
"constant"
