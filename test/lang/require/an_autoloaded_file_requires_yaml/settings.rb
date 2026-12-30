require "yaml"
require "json"

module Settings
  def self.read(text) = YAML.load(text)
  def self.versions = [YAML::VERSION, JSON::VERSION].map(&:class)
end
