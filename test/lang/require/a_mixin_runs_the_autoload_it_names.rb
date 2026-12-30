# `include M` READS the constant `M`, and a read is what runs an `autoload`
# target. The ancestry edit happens at compile time, so the module's own file
# never ran: `Options.included` fired before `Options::ClassMethods` had a
# body, and a method the module installs at load time did not exist.
#
# temple, kramdown and i18n are all this shape. `Slim::Parser`'s first line
# calls the `define_options` that `include Mixins::Options` supplies.

module Lib
  autoload :Options, "#{__dir__}/a_mixin_runs_the_autoload_it_names/options"
  autoload :Settings, "#{__dir__}/a_mixin_runs_the_autoload_it_names/settings"
  autoload :Loud, "#{__dir__}/a_mixin_runs_the_autoload_it_names/loud"
end

puts "start"

class Parser
  include Lib::Options
  p define_options(:file)
end

module Converter
  extend ::Lib::Settings
  p setting(:engine)
end

class Speaker
  prepend Lib::Loud
  def say = "hi"
end
p Speaker.new.say
__END__
start
options.rb ran
[:file]
settings.rb ran
"set engine"
loud.rb ran
"hi!"
