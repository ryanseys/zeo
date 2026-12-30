# One passing example.
require "rspec/core"
require "rspec/expectations"
require "stringio"
RSpec.describe("addition") { it("adds") { expect(1 + 1).to eq 2 } }
p RSpec::Core::Runner.run([], StringIO.new, StringIO.new)
__END__
0
