# `p` leaves nothing of its own in `$stdout`'s buffer; `puts` may.
require "tempfile"

Tempfile.create("out") do |file|
  before = $stdout
  sizes = []
  begin
    $stdout = file
    puts "held"
    sizes << File.size(file.path)
    p :written
    sizes << File.size(file.path)
    print "held again"
    p
    sizes << File.size(file.path)
  ensure
    $stdout = before
  end
  p sizes
end

__END__
[0, 14, 24]
