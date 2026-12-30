module Warning
  def self.warn(message, **options)
    print "seen: ", message.sub(/\A.*?:(\d+): /, 'line \1: ')
  end
end

module Holder
  A = 1
end
Holder.const_set(:A, 2)
__END__
seen: line 10: warning: already initialized constant Holder::A
seen: line 8: warning: previous definition of A was here
