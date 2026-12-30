puts "settings.rb ran"
module Lib
  module Settings
    PREFIX = "set"
    def setting(name) = "#{PREFIX} #{name}"
  end
end
