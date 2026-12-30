# A program may open a module that a library also defines, before anything
# requires that library or without ever doing so. RubyGems does it to have
# Psych's error classes when Psych itself is not loaded.
unless defined?(Psych::VERSION)
  module Psych
    class Exception < ::RuntimeError; end
    class SyntaxError < Exception; end
  end
end

p Psych, Psych::SyntaxError.superclass
p defined?(Psych::VERSION)

def load_it = require("yaml")
load_it if ARGV[0]
__END__
Psych
Psych::Exception
nil
