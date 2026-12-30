# A `require` with a computed name can load any library, so the names of zeo's
# own ones wait for it. A program that writes `module JSON` itself has the
# constant from that line, and can use it inside the module.
feature = "set"
require feature
p defined?(JSON), defined?(Date)

module JSON
  class Broken < StandardError; end
  class TooDeep < Broken; end
  class Endless < TooDeep; end
end
p JSON::Endless.ancestors.take(3), defined?(JSON), defined?(Date)

class Date
  Early = Class.new(StandardError)
  class Late < Early; end
end
p Date::Late.superclass, defined?(Date)
__END__
nil
nil
[JSON::Endless, JSON::TooDeep, JSON::Broken]
"constant"
nil
Date::Early
"constant"
