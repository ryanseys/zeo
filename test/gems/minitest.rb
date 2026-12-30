# One passing test. The report has times in it, so it goes elsewhere.
require "minitest"
require "stringio"
class AdditionTest < Minitest::Test
  def test_adds = assert_equal(2, 1 + 1)
end
$stdout = StringIO.new
ok = Minitest.run(["--seed", "1"])
$stdout = STDOUT
p ok
__END__
true
