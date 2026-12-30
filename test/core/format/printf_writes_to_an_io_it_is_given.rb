# `printf` takes the object to write to when its first argument is not a
# String, and goes through that object's own `write`.

class Sink
  def write(text) = puts("wrote #{text.inspect}")
end

printf("%d\n", 1)
p printf
printf(Sink.new, "%s-%s", 1, 2)
printf($stdout, "to stdout %x\n", 255)
$stdout.printf("%05d\n", 42)
begin
  printf(Sink.new)
rescue ArgumentError => e
  puts e.message
end
begin
  format
rescue ArgumentError => e
  puts e.message
end
__END__
1
nil
wrote "1-2"
to stdout ff
00042
too few arguments
too few arguments
